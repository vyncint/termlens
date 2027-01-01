//! The output a program writes to its terminal, cut into pieces that can be
//! left out one at a time.

/// What a program writes, in pieces: a character, a control, an escape
/// sequence, or a run of text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub(crate) struct Stream(pub(crate) Vec<Vec<u8>>);

impl Stream {
    /// `bytes` with every character, control and escape sequence a piece of
    /// its own. Nothing is lost: the pieces joined are `bytes`, whether or
    /// not a terminal could make sense of them.
    pub(crate) fn cut(bytes: &[u8]) -> Self {
        let mut pieces = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(first_piece(rest));
            pieces.push(piece.to_vec());
            rest = after;
        }
        Self(pieces)
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.0.concat()
    }

    /// The bytes as `printf '…'` takes them in any shell, and as
    /// [`Stream::read`] reads them back.
    pub(crate) fn quoted(&self) -> String {
        quoted(&self.bytes())
    }

    /// The bytes that [`Stream::quoted`] wrote, or that somebody typed: the
    /// escapes of `printf` (`\033`, `\n`, `\\`), and `\e` and `\x1b`.
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            if c == '%' {
                // `printf` writes one `%` for two.
                rest = rest.strip_prefix('%').unwrap_or(rest);
            }
            if c != '\\' {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            let (radix, most, after) = match rest.strip_prefix('x') {
                Some(after) => (16, 2, after),
                None => (8, 3, rest),
            };
            let digits = after
                .bytes()
                .take(most)
                .take_while(|b| char::from(*b).is_digit(radix))
                .count();
            if digits > 0 {
                let value = u32::from_str_radix(&after[..digits], radix)
                    .ok()
                    .and_then(|v| u8::try_from(v).ok())
                    .ok_or_else(|| format!("`\\{}` is no byte", &after[..digits]))?;
                out.push(value);
                rest = &after[digits..];
                continue;
            }
            let name = rest.chars().next().ok_or("a backslash at the end")?;
            out.push(match name {
                'e' | 'E' => 0x1b,
                'a' => 0x07,
                'b' => 0x08,
                't' => b'\t',
                'n' => b'\n',
                'v' => 0x0b,
                'f' => 0x0c,
                'r' => b'\r',
                '\\' => b'\\',
                other => return Err(format!("`\\{other}` is no escape")),
            });
            rest = &rest[name.len_utf8()..];
        }
        Ok(Self::cut(&out))
    }
}

/// See [`Stream::quoted`].
pub(crate) fn quoted(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '%' => out.push_str("%%"),
                '\\' => out.push_str("\\\\"),
                '\r' => out.push_str("\\r"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                // The quotes around it, and what is not to be seen or would
                // join the character before it.
                '\'' | '\0'..='\x1f' | '\x7f'..='\u{a0}' => octal(&mut out, c),
                c if joins(c) => octal(&mut out, c),
                c => out.push(c),
            }
        }
        for byte in chunk.invalid() {
            out.push_str(&format!("\\{byte:03o}"));
        }
    }
    out
}

fn octal(out: &mut String, c: char) {
    for byte in c.encode_utf8(&mut [0; 4]).bytes() {
        out.push_str(&format!("\\{byte:03o}"));
    }
}

/// Whether `c` is drawn onto the character before it, or changes how that
/// one is drawn. The marks the comparison itself writes, and the blocks most
/// of the others are in; it only decides how a byte is printed here.
pub(crate) fn joins(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{200b}'..='\u{200f}' | '\u{3099}' | '\u{309a}'
        | '\u{fe00}'..='\u{fe0f}')
}

/// Whether a piece is one character that takes two columns. Only the blocks
/// the comparison writes from: East Asian text and emoji.
pub(crate) fn is_wide(piece: &[u8]) -> bool {
    let mut chars = match std::str::from_utf8(piece) {
        Ok(text) => text.chars(),
        Err(_) => return false,
    };
    matches!(
        (chars.next(), chars.next()),
        (
            Some(
                '\u{1100}'..='\u{115f}'
                | '\u{2e80}'..='\u{a4cf}'
                | '\u{ac00}'..='\u{d7a3}'
                | '\u{f900}'..='\u{faff}'
                | '\u{ff01}'..='\u{ff60}'
                | '\u{1f300}'..='\u{1faff}',
            ),
            None,
        )
    )
}

/// Whether a piece is a character without a column of its own.
pub(crate) fn is_mark(piece: &[u8]) -> bool {
    std::str::from_utf8(piece).is_ok_and(|text| !text.is_empty() && text.chars().all(joins))
}

/// Whether a piece is drawn, and no control or sequence.
pub(crate) fn is_text(piece: &[u8]) -> bool {
    !matches!(piece.first(), None | Some(0..=0x1f | 0x7f))
}

/// Whether a piece is a sequence that has not come to its end, so that what
/// follows belongs to it.
pub(crate) fn is_open(piece: &[u8]) -> bool {
    piece.first() == Some(&ESC) && first_piece(&[piece, b"m"].concat()) > piece.len()
}

const ESC: u8 = 0x1b;

/// How many bytes the first piece of `bytes` has.
fn first_piece(bytes: &[u8]) -> usize {
    match bytes[0] {
        ESC => escape(bytes),
        0..=0x7f => 1,
        // One character, or the byte alone when it starts none.
        _ => match std::str::from_utf8(&bytes[..bytes.len().min(4)]) {
            Ok(text) => text.chars().next().map_or(1, char::len_utf8),
            Err(e) if e.valid_up_to() > 0 => std::str::from_utf8(&bytes[..e.valid_up_to()])
                .ok()
                .and_then(|text| text.chars().next())
                .map_or(1, char::len_utf8),
            Err(_) => 1,
        },
    }
}

/// Whether a terminal carries this out inside a sequence, and then goes on
/// with the sequence. ESC, CAN and SUB end it instead.
fn goes_inside(byte: u8) -> bool {
    matches!(byte, 0..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f)
}

/// How many bytes the escape sequence at the start of `bytes` has, with the
/// controls inside it. One that is cut off, by the end or by a byte that ends
/// it, goes up to there.
fn escape(bytes: &[u8]) -> usize {
    let ends_early = |b: u8| matches!(b, ESC | 0x18 | 0x1a);
    let inside = bytes[1..].iter().take_while(|b| goes_inside(**b)).count();
    let Some(&kind) = bytes.get(1 + inside) else {
        return bytes.len();
    };
    let rest = || bytes.iter().enumerate().skip(2 + inside);
    match kind {
        b'[' => {
            for (i, &b) in rest() {
                if ends_early(b) {
                    return i;
                }
                if (0x40..=0x7e).contains(&b) {
                    return i + 1;
                }
                // So does a character past U+00FF, which is lost with it. A
                // mark goes to the character before the sequence instead.
                let character = &bytes[i..i + first_piece(&bytes[i..])];
                if b > 0xc3 && character.len() > 1 && !is_mark(character) {
                    return i + character.len();
                }
            }
            bytes.len()
        }
        // A string, which BEL ends for an OSC and `ESC \` for all of them.
        b']' | b'P' | b'_' | b'^' | b'X' => {
            for (i, &b) in rest() {
                match b {
                    0x07 if kind == b']' => return i + 1,
                    ESC if bytes.get(i + 1) == Some(&b'\\') => return i + 2,
                    b if ends_early(b) => return i,
                    _ => {}
                }
            }
            bytes.len()
        }
        _ => {
            for (i, &b) in bytes.iter().enumerate().skip(1) {
                if (0x30..=0x7e).contains(&b) {
                    return i + 1;
                }
                if !(0x20..0x30).contains(&b) && !goes_inside(b) {
                    // What ends it, or a character of more than one byte.
                    return i;
                }
            }
            bytes.len()
        }
    }
}

/// The controls inside a sequence, and the sequence without them. `None` for
/// one that has none, and for a string, where they are part of the text.
pub(crate) fn controls_apart(piece: &[u8]) -> Option<(Vec<Vec<u8>>, Vec<u8>)> {
    let (first, rest) = piece.split_first()?;
    let (inside, without): (Vec<u8>, Vec<u8>) = rest.iter().partition(|b| goes_inside(**b));
    if *first != ESC
        || inside.is_empty()
        || matches!(without.first(), Some(b']' | b'P' | b'_' | b'^' | b'X'))
    {
        return None;
    }
    let inside = inside.into_iter().map(|b| vec![b]).collect();
    Some((inside, [&[ESC], without.as_slice()].concat()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(bytes: &[u8]) -> Vec<String> {
        Stream::cut(bytes).0.iter().map(|p| quoted(p)).collect()
    }

    #[test]
    fn a_stream_is_cut_at_every_character_and_sequence() {
        assert_eq!(
            pieces("a東\r\x1b[2;4r\x1b]2;hi\x07\x1b(0\x1b7\x1b]2;x\x1b\\b".as_bytes()),
            [
                "a",
                "東",
                "\\r",
                "\\033[2;4r",
                "\\033]2;hi\\007",
                "\\033(0",
                "\\0337",
                "\\033]2;x\\033\\\\",
                "b"
            ]
        );
    }

    #[test]
    fn what_is_cut_off_or_ended_early_is_a_piece_too() {
        assert_eq!(pieces(b"\x1b[3\x18m"), ["\\033[3", "\\030", "m"]);
        assert_eq!(pieces(b"\x1b[3\x1b[mx"), ["\\033[3", "\\033[m", "x"]);
        assert_eq!(pieces(b"\x1b"), ["\\033"]);
        assert_eq!(pieces(b"\x1b[3"), ["\\033[3"]);
        assert_eq!(pieces(b"\x1b]2;x"), ["\\033]2;x"]);
        assert_eq!(pieces(b"\xe6\x9da\xff"), ["\\346", "\\235", "a", "\\377"]);
        // The first of the two is lost, and the second is drawn.
        assert_eq!(pieces("\x1b[2東東".as_bytes()), ["\\033[2東", "東"]);
        assert_eq!(pieces("\x1b[é1m東".as_bytes()), ["\\033[é1m", "東"]);
        let mark = "\x1b[1\u{301}mx".as_bytes();
        assert_eq!(pieces(mark), ["\\033[1\\314\\201m", "x"]);
    }

    /// A terminal carries such a control out and goes on with the sequence, so
    /// the two cannot be parted without changing what they mean.
    #[test]
    fn a_control_inside_a_sequence_is_no_end_of_it() {
        assert_eq!(pieces(b"\x1b\rcx"), ["\\033\\rc", "x"]);
        assert_eq!(pieces(b"\x1b(\r0x"), ["\\033(\\r0", "x"]);
        assert_eq!(pieces(b"\x1b\x7f[5\nHx"), ["\\033\\177[5\\nH", "x"]);
        assert_eq!(pieces(b"\x1b\r\x1b[mx"), ["\\033\\r", "\\033[m", "x"]);
        assert_eq!(pieces("\x1bé".as_bytes()), ["\\033", "é"]);
        let apart = |piece: &[u8]| {
            controls_apart(piece).map(|(inside, without)| {
                let mut all: Vec<String> = inside.iter().map(|p| quoted(p)).collect();
                all.push(quoted(&without));
                all.join(" ")
            })
        };
        assert_eq!(apart(b"\x1b\x7f[5\nH").unwrap(), "\\177 \\n \\033[5H");
        // None inside; the end of a string; the text of one; no sequence.
        for whole in [&b"\x1b[5H"[..], b"\x1b]2;a\x07", b"\x1b]2;a\nb\x07", b"\n"] {
            assert_eq!(apart(whole), None, "{whole:?}");
        }
    }

    #[test]
    fn a_sequence_is_open_until_its_last_byte() {
        for open in [
            "\x1b",
            "\x1b\r",
            "\x1b[",
            "\x1b[5;\n",
            "\x1b(",
            "\x1b]2;a",
            "\x1bPq",
        ] {
            assert!(is_open(open.as_bytes()), "{open:?}");
        }
        for done in [
            "a",
            "\n",
            "\x1b[m",
            "\x1b(0",
            "\x1b7",
            "\x1b]2;a\x07",
            "\x1bPq\x1b\\",
        ] {
            assert!(!is_open(done.as_bytes()), "{done:?}");
        }
        assert!(is_text("東".as_bytes()) && is_text(b"\x85") && is_text(b" "));
        assert!(!is_text(b"\x7f") && !is_text(b"\x1b[m") && !is_text(b"\r"));
    }

    #[test]
    fn a_stream_reads_back_as_it_was_written() {
        for bytes in [
            "\x1b[2;4r100% 'so' \\ 東e\u{301}\u{a0}\r\n\t\x07".as_bytes(),
            b"\xff\x000\x1b[3",
        ] {
            let stream = Stream::cut(bytes);
            let back = Stream::read(&stream.quoted()).unwrap();
            assert_eq!(back, stream, "{}", stream.quoted());
        }
    }

    #[test]
    fn a_stream_can_be_typed_in_the_other_common_ways() {
        let typed = Stream::read(r"\e[1m\x1b[2m\033[3m").unwrap();
        assert_eq!(typed.bytes(), b"\x1b[1m\x1b[2m\x1b[3m");
        assert!(Stream::read(r"\q").is_err());
        assert!(Stream::read("\\").is_err());
    }
}
