//! Makes a stream that shows a difference as short as it can be.

use std::collections::HashMap;

use crate::stream::{controls_apart, is_text, Stream};

/// After this many tries the best so far is good enough.
const MOST_TRIES: usize = 2000;

/// The shortest stream that still fails on a screen of `cols` columns: first
/// by leaving pieces out, then by writing the ones that are left in a simpler
/// way, and so on.
pub(crate) fn shrink<E>(
    stream: &Stream,
    cols: u16,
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
        simplify(&mut best, cols, &mut fails)?;
        spell_out(&mut best, &mut fails)?;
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

/// Writes each piece in the simplest way that still fails.
fn simplify<E>(
    best: &mut Stream,
    cols: u16,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    for at in 0..best.0.len() {
        'again: loop {
            for simpler in simpler(&best.0[at], cols) {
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
    // The letters in the order of the alphabet, which makes two streams that
    // are the same but for their letters one and the same.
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
/// only in a stream that is about REP.
fn spell_out<E>(
    best: &mut Stream,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    for at in (1..best.0.len()).rev() {
        let Some((b"\x1b[", count, b"b")) = parameters(&best.0[at]) else {
            continue;
        };
        let count = if count.is_empty() {
            Ok(1)
        } else {
            count.parse::<usize>()
        };
        let before = best.0[at - 1].clone();
        if let (Ok(count @ 1..=MOST_REPEATED), true) = (count, is_text(&before)) {
            let mut candidate = best.clone();
            candidate.0.splice(at..=at, vec![before; count]);
            if fails(&candidate)? {
                *best = candidate;
            }
        }
    }
    Ok(())
}

/// A REP of more would make the stream longer than anybody reads.
const MOST_REPEATED: usize = 200;

/// Does nothing where no attribute is set, and ends a run of text as any
/// control does.
const NOTHING: &[u8] = b"\x1b[m";

/// Simpler ways to write a piece, the simplest first. Each is simpler than
/// the piece in a way that comes to an end.
fn simpler(piece: &[u8], cols: u16) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    if !is_text(piece) && piece != NOTHING {
        out.push(NOTHING.to_vec());
    }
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
                // The same in whole rows, for a REP that has to end in the
                // column where it does.
                let cols = u32::from(cols).max(1);
                let rows = if after == b"b" { number / cols } else { 0 };
                let fewer_rows = (1..=16)
                    .filter(|_| rows > 0)
                    .map(|n| number - cols * rows.div_ceil(1 << n));
                for less in [1, 2].into_iter().chain(halves).chain(fewer_rows) {
                    if less < number && less > 0 {
                        let less = less.to_string();
                        let mut smaller = each.clone();
                        smaller[at] = &less;
                        out.push(with(&smaller.join(";")));
                    }
                }
            }
        }
    } else if let Ok(text) = std::str::from_utf8(piece) {
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            if c as u32 > 0x7f {
                // A letter; or one character for all that are wide.
                out.push(b"x".to_vec());
                if c != '漢' {
                    out.push("漢".as_bytes().to_vec());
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

    /// The REPs of `stream` that have a letter before them, and how many
    /// letters it draws.
    fn repeats(stream: &str) -> (usize, usize) {
        let (mut repeats, mut letters, mut letter) = (0, 0, false);
        for piece in Stream::cut(stream.as_bytes()).0 {
            match parameters(&piece) {
                Some((_, count, b"b")) if letter => {
                    repeats += 1;
                    letters += count.parse().unwrap_or(1);
                    letter = false;
                }
                _ => {
                    letter = is_text(&piece);
                    letters += usize::from(letter);
                }
            }
        }
        (repeats, letters)
    }

    #[test]
    fn a_repeat_becomes_what_it_repeats_unless_it_matters_itself() {
        assert_eq!(shortest("a\x1b[9b", |s| repeats(s).1 > 4), "abcde");
        assert_eq!(shortest("a\x1b[9b", |s| repeats(s).0 > 0), "a\\033[b");
        // As one that fills three rows of 20 columns.
        let full = |s: &str| repeats(s).1 > 59 && repeats(s).1 % 20 == 0;
        assert_eq!(shortest("a\x1b[999b", full).len(), 60);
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
            Ok::<_, Infallible>(repeats(std::str::from_utf8(&bytes).unwrap()).0 > 0)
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
