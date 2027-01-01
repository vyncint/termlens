//! The output that this repository's tests write, and its saved screens.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use termlens::Screen;

use crate::generate::Size;
use crate::stream::Stream;

/// A stream and where it is from.
#[derive(Debug, Clone)]
pub(crate) struct Collected {
    pub(crate) from: String,
    pub(crate) stream: Stream,
    pub(crate) size: Size,
}

/// The screens a test's output is written to: a small one, where it reaches
/// the edges, and the one most tests have.
const SIZES: [Size; 2] = [Size { cols: 20, rows: 6 }, Size { cols: 80, rows: 24 }];

/// Every string in the repository's Rust files that holds something for a
/// terminal, and every saved screen as the output that draws it.
pub(crate) fn collect(root: &Path) -> io::Result<Vec<Collected>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |from: &str, stream: Stream, size: Size| {
        if seen.insert((stream.clone(), size)) {
            out.push(Collected {
                from: from.to_owned(),
                stream,
                size,
            });
        }
    };
    for path in files(root, &["crates", "fixtures"], ".rs")? {
        let source = std::fs::read_to_string(&path)?;
        let name = path.strip_prefix(root).unwrap_or(&path).display();
        for (line, literal) in literals(&source) {
            if let Some(stream) = output(&literal) {
                for size in SIZES {
                    add(&format!("{name}:{line}"), stream.clone(), size);
                }
            }
        }
    }
    for path in files(root, &["crates"], ".txt")? {
        let text = std::fs::read_to_string(&path)?.replace("\r\n", "\n");
        // Not every text file is a screen.
        let Ok(screen) = Screen::parse(&text) else {
            continue;
        };
        let (cols, rows) = screen.size();
        if cols > 80 || rows > 24 {
            continue;
        }
        let name = path.strip_prefix(root).unwrap_or(&path).display();
        // For a terminal in raw mode, as a program draws it.
        let drawn = screen.to_ansi().replace('\n', "\r\n");
        add(
            &name.to_string(),
            Stream::cut(drawn.as_bytes()),
            Size { cols, rows },
        );
    }
    Ok(out)
}

/// The files below `folders` whose names end in `ending`, in order.
fn files(root: &Path, folders: &[&str], ending: &str) -> io::Result<Vec<PathBuf>> {
    let mut left: Vec<PathBuf> = folders.iter().map(|f| root.join(f)).collect();
    let mut out = Vec::new();
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                left.push(path);
            } else if path.to_string_lossy().ends_with(ending) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// What `literal` writes to a terminal, when it is something a terminal acts
/// on and both can be asked about.
fn output(literal: &[u8]) -> Option<Stream> {
    let mut stream = Stream::cut(&without_holes(literal));
    if !literal.contains(&0x1b) {
        // A test hands `printf` in a shell, and the fixtures, their escapes
        // as text.
        let text = std::str::from_utf8(literal).ok()?;
        let text = match text.split_once("printf '") {
            Some((_, rest)) => rest.split('\'').next()?,
            None => text,
        };
        if ![r"\033", r"\e", r"\x1b"].iter().any(|e| text.contains(e)) {
            let controls = |b: &u8| (1..0x20).contains(b) && !b"\n\t".contains(b);
            return literal.iter().any(controls).then_some(stream);
        }
        stream = Stream::read(&String::from_utf8_lossy(&without_holes(text.as_bytes()))).ok()?;
    }
    (!stream.0.iter().any(|piece| is_left_out(piece))).then_some(stream)
}

/// Whether a piece makes the comparison pointless, or would change the xterm
/// that the next stream is written to.
fn is_left_out(piece: &[u8]) -> bool {
    match piece {
        // A picture. This xterm is built without them.
        [0x1b, b'P' | b'_' | b'^' | b'X', ..] | [0x1b, b']', b'1', b'3', b'3', b'7', ..] => true,
        // A window's size, its place, its icon.
        [0x1b, b'[', .., b't'] => true,
        _ => false,
    }
}

/// `literal` with a 2 for every hole that `format!` fills: `{}`, `{row}`.
fn without_holes(literal: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = literal;
    while let Some((&b, after)) = rest.split_first() {
        let end = after.iter().position(|b| *b == b'}');
        match end {
            Some(end)
                if b == b'{'
                    && after[..end]
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || b"_:?.".contains(b)) =>
            {
                out.push(b'2');
                rest = &after[end + 1..];
            }
            _ => {
                out.push(b);
                rest = after;
            }
        }
    }
    out
}

/// The string literals of a Rust file, each with its line and as the bytes
/// it stands for. Comments and character literals are passed over.
fn literals(source: &str) -> Vec<(usize, Vec<u8>)> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    let mut line = 1;
    while at < bytes.len() {
        let from = at;
        match &bytes[at..] {
            [b'/', b'/', ..] => {
                at += bytes[at..].iter().take_while(|b| **b != b'\n').count();
            }
            [b'/', b'*', ..] => {
                let mut depth = 0;
                loop {
                    match &bytes[at..] {
                        [b'/', b'*', ..] => {
                            depth += 1;
                            at += 2;
                        }
                        [b'*', b'/', ..] => {
                            depth -= 1;
                            at += 2;
                        }
                        [] => break,
                        _ => at += 1,
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            // A character, and not the beginning of a lifetime.
            [b'\'', b'\\', ..] => {
                at += 3;
                at += bytes[at.min(bytes.len())..]
                    .iter()
                    .take_while(|b| **b != b'\'')
                    .count()
                    + 1;
            }
            [b'\'', b'"', b'\'', ..] => at += 3,
            [b'r', rest @ ..] if !continues_a_word(bytes, at) => {
                let hashes = rest.iter().take_while(|b| **b == b'#').count();
                if rest.get(hashes) == Some(&b'"') {
                    let end = [b"\"".as_slice(), &b"#".repeat(hashes)].concat();
                    let body = &rest[hashes + 1..];
                    let length = body
                        .windows(end.len())
                        .position(|w| w == end.as_slice())
                        .unwrap_or(body.len());
                    out.push((line, body[..length].to_vec()));
                    at += 2 + hashes + length + end.len();
                } else {
                    at += 1;
                }
            }
            [b'"', ..] => {
                let (literal, length) = quoted_literal(&bytes[at + 1..]);
                out.push((line, literal));
                at += 1 + length;
            }
            _ => at += 1,
        }
        at = at.min(bytes.len());
        line += bytes[from..at].iter().filter(|b| **b == b'\n').count();
    }
    out
}

/// Whether the byte at `at` belongs to the name that the one before it is
/// in. `br"…"` and `cr"…"` begin a literal all the same.
fn continues_a_word(bytes: &[u8], at: usize) -> bool {
    let word = |i: usize| {
        i.checked_sub(1)
            .and_then(|i| bytes.get(i))
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    };
    word(at) && !(matches!(bytes[at - 1], b'b' | b'c') && !word(at - 1))
}

/// The literal whose opening quote is in front of `bytes`, and how many
/// bytes it has with its closing one.
fn quoted_literal(bytes: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&b) = bytes.get(at) {
        at += 1;
        if b == b'"' {
            break;
        }
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let escape = bytes.get(at).copied().unwrap_or(b'\\');
        at += 1;
        match escape {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'0' => out.push(0),
            b'x' => {
                let digits = bytes.get(at..at + 2).unwrap_or_default();
                let value = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|d| u8::from_str_radix(d, 16).ok());
                out.extend(value);
                at += 2;
            }
            b'u' => {
                let length = bytes[at.min(bytes.len())..]
                    .iter()
                    .take_while(|b| **b != b'}')
                    .count();
                let digits: String = bytes[at.min(bytes.len())..]
                    .iter()
                    .take(length)
                    .skip(1)
                    .filter(|b| **b != b'_')
                    .map(|b| char::from(*b))
                    .collect();
                if let Some(c) = u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                at += length + 1;
            }
            // The line goes on in the next one, without its indentation.
            b'\n' | b'\r' => {
                at += bytes[at.min(bytes.len())..]
                    .iter()
                    .take_while(|b| b.is_ascii_whitespace())
                    .count();
            }
            other => out.push(other),
        }
    }
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_literals_of_a_file_are_read_as_rust_reads_them() {
        let source = r####"
// "not this" one
/* nor /* "this" */ "one" */
let a = "x\x1b[1m\u{1b}[2;3H\n\"\\";
let b = b"\x1b]2;t\x07"; let c = '"'; let d = '\''; let e: &'static str = "é";
let f = r"\033[1m"; let g = br#"a"b"#; let letter = for_r"not raw";
let h = "on\
         e";
"####;
        let got = literals(source);
        let texts: Vec<(usize, String)> = got
            .iter()
            .map(|(line, bytes)| (*line, String::from_utf8_lossy(bytes).into_owned()))
            .collect();
        let want = [
            (4, "x\x1b[1m\x1b[2;3H\n\"\\"),
            (5, "\x1b]2;t\x07"),
            (5, "é"),
            (6, r"\033[1m"),
            (6, "a\"b"),
            (6, "not raw"),
            (7, "one"),
        ];
        assert_eq!(texts, want.map(|(line, text)| (line, text.to_owned())));
    }

    #[test]
    fn what_a_literal_writes_is_taken_from_each_way_to_write_it() {
        let quoted = |literal: &[u8]| output(literal).map(|s| s.quoted());
        for (literal, want) in [
            (&b"\x1b[{row};{}Hab"[..], Some("\\033[2;2Hab")),
            (br"printf '\033[1mab\n'; read x", Some("\\033[1mab\\n")),
            (br"\e[1mx\x1b[2m", Some("\\033[1mx\\033[2m")),
            (b"a\x08b", Some("a\\010b")),
            // Nothing a terminal acts on, or nothing that is compared.
            (b"hello\n", None),
            (b"\x1bPq#0\x1b\\", None),
            (b"\x1b[8;24;80t", None),
        ] {
            assert_eq!(quoted(literal).as_deref(), want, "{literal:?}");
        }
    }

    #[test]
    fn the_repository_has_streams_of_both_kinds() {
        let all = collect(crate::repository()).unwrap();
        let from = |what: &str| all.iter().filter(|c| c.from.contains(what)).count();
        assert!(from(".rs:") > 500, "{}", from(".rs:"));
        assert!(from("/compat/") > 10, "{}", from("/compat/"));
    }
}
