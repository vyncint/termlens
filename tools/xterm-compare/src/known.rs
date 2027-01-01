//! The list of known differences, `known-differences.txt`.

use crate::generate::Size;
use crate::picture::Part;
use crate::stream::Stream;

/// One entry of the list.
#[derive(Debug, Clone)]
pub(crate) struct Known {
    pub(crate) name: String,
    /// The shortest stream that shows it, and the screen it shows it on.
    pub(crate) stream: Stream,
    pub(crate) size: Size,
    pub(crate) parts: Vec<Part>,
    /// What a stream must hold to show this difference: each pattern
    /// matches a piece of it.
    needs: Vec<Pattern>,
    pub(crate) why: String,
}

/// A piece, with `*` for any bytes; or `<wide>`, any wide character.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    Wide,
    Like(Vec<Vec<u8>>),
}

impl Pattern {
    fn read(text: &str) -> Result<Self, String> {
        if text == "<wide>" {
            return Ok(Self::Wide);
        }
        let parts: Result<Vec<Vec<u8>>, String> = text
            .split('*')
            .map(|part| Stream::read(part).map(|s| s.bytes()))
            .collect();
        parts.map(Self::Like)
    }

    fn matches(&self, piece: &[u8]) -> bool {
        match self {
            Self::Wide => crate::stream::is_wide(piece),
            Self::Like(parts) => {
                let (first, rest) = parts.split_first().expect("a split has one part");
                let Some(mut left) = piece.strip_prefix(first.as_slice()) else {
                    return false;
                };
                let Some((last, middle)) = rest.split_last() else {
                    return left.is_empty();
                };
                for part in middle {
                    let Some(at) = find(left, part) else {
                        return false;
                    };
                    left = &left[at + part.len()..];
                }
                left.ends_with(last)
            }
        }
    }
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    if what.is_empty() {
        return Some(0);
    }
    bytes.windows(what.len()).position(|w| w == what)
}

impl Known {
    /// Whether this is why `shortest`, which cannot be made shorter, differs
    /// in `part`.
    pub(crate) fn explains(&self, part: Part, shortest: &Stream) -> bool {
        self.parts.contains(&part)
            && self
                .needs
                .iter()
                .all(|need| shortest.0.iter().any(|piece| need.matches(piece)))
    }

    /// `stream` without the pieces that bring this difference about, so that
    /// another one behind it shows.
    pub(crate) fn taken_out_of(&self, stream: &Stream) -> Stream {
        let mut out = stream.clone();
        out.0.retain(|piece| !self.needs[0].matches(piece));
        out
    }
}

/// Reads the list. Each entry begins with its name in brackets and goes on
/// with lines `key: value`; a line that begins with a blank goes on with the
/// value before it, and one that begins with `#` is a comment.
pub(crate) fn read(list: &str) -> Result<Vec<Known>, String> {
    let mut entries: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (number, line) in list.lines().enumerate() {
        let wrong = |what: &str| format!("line {}: {what}", number + 1);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.strip_suffix(']').ok_or_else(|| wrong("no `]`"))?;
            if entries.iter().any(|(other, _)| other == name) {
                return Err(wrong("this name is there twice"));
            }
            entries.push((name.to_owned(), Vec::new()));
            continue;
        }
        let (_, fields) = entries
            .last_mut()
            .ok_or_else(|| wrong("no name in brackets before this"))?;
        if line.starts_with([' ', '\t']) {
            let (_, value) = fields
                .last_mut()
                .ok_or_else(|| wrong("nothing that this goes on with"))?;
            value.push(' ');
            value.push_str(line.trim());
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| wrong("neither `key: value` nor a name in brackets"))?;
        if !["size", "stream", "parts", "needs", "why"].contains(&key) {
            return Err(wrong(&format!("no such key as `{key}`")));
        }
        if fields.iter().any(|(other, _)| other == key) {
            return Err(wrong(&format!("`{key}` is there twice")));
        }
        fields.push((key.to_owned(), value.trim().to_owned()));
    }
    entries
        .into_iter()
        .map(|(name, fields)| entry(&name, &fields).map_err(|what| format!("[{name}]: {what}")))
        .collect()
}

fn entry(name: &str, fields: &[(String, String)]) -> Result<Known, String> {
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, value)| k == key && !value.is_empty())
            .map(|(_, value)| value.as_str())
            .ok_or_else(|| format!("no `{key}`"))
    };
    let parts = field("parts")?
        .split_whitespace()
        .map(|word| {
            Part::ALL
                .into_iter()
                .find(|part| part.name() == word)
                .ok_or_else(|| format!("`{word}` is no part of a picture"))
        })
        .collect::<Result<Vec<Part>, String>>()?;
    let needs = field("needs")?
        .split_whitespace()
        .map(Pattern::read)
        .collect::<Result<Vec<Pattern>, String>>()?;
    let known = Known {
        name: name.to_owned(),
        stream: Stream::read(field("stream")?)?,
        size: field("size")?.parse()?,
        parts,
        needs,
        why: field("why")?.to_owned(),
    };
    if !known.explains(known.parts[0], &known.stream) {
        return Err("its own stream does not hold what it `needs`".to_owned());
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "# a comment\n\n[one]\nsize: 20x6\nstream: a\\n\\033[2;3Hb\n\
        parts: text look\nneeds: \\033[*H a\nwhy: It is\n  meant.\n";

    fn stream(text: &str) -> Stream {
        Stream::read(text).unwrap()
    }

    #[test]
    fn an_entry_reads() {
        let list = read(ENTRY).unwrap();
        assert_eq!(list.len(), 1);
        let one = &list[0];
        assert_eq!(one.name, "one");
        assert_eq!(one.stream.bytes(), b"a\n\x1b[2;3Hb");
        assert_eq!(one.parts, [Part::Text, Part::Look]);
        assert_eq!(one.why, "It is meant.");
    }

    #[test]
    fn an_entry_explains_what_has_its_part_and_all_it_needs() {
        let one = &read(ENTRY).unwrap()[0];
        assert!(one.explains(Part::Text, &stream(r"xa\033[H")));
        assert!(one.explains(Part::Look, &stream(r"\033[17Ha")));
        assert!(!one.explains(Part::Cursor, &stream(r"xa\033[H")));
        assert!(!one.explains(Part::Text, &stream(r"xa\033[K")));
        assert!(!one.explains(Part::Text, &stream(r"x\033[H")));
        let rest = one.taken_out_of(&stream(r"a\033[3Hb\033[H\033[K"));
        assert_eq!(rest, stream(r"ab\033[K"));
    }

    #[test]
    fn a_pattern_matches_a_whole_piece() {
        for (pattern, piece, yes) in [
            (r"\033[*m", r"\033[1;31m", true),
            (r"\033[*m", r"\033[m", true),
            (r"\033[*m", r"\033[1H", false),
            (r"\033[*44*m", r"\033[1;44m", true),
            (r"\033[*44*m", r"\033[1;45m", false),
            (r"\033[4h", r"\033[4h", true),
            (r"\033[4h", r"\033[44h", false),
            (r"\n", r"\n", true),
            ("<wide>", "漢", true),
            ("<wide>", "😀", true),
            ("<wide>", "é", false),
            ("<wide>", "a", false),
        ] {
            let piece = stream(piece).bytes();
            let pattern = Pattern::read(pattern).unwrap();
            assert_eq!(pattern.matches(&piece), yes, "{pattern:?}");
        }
    }

    #[test]
    fn a_list_that_is_wrong_says_where() {
        for (list, says) in [
            ("stream: a\n", "line 1: no name"),
            ("[one\n", "line 1: no `]`"),
            ("[one]\nbla\n", "line 2: neither"),
            ("[one]\ncolour: red\n", "line 2: no such key"),
            ("[one]\nwhy: a\nwhy: b\n", "line 3: `why` is there twice"),
            ("[one]\nwhy: a\n", "[one]: no `parts`"),
            (&ENTRY.replace("text", "sound"), "`sound` is no part"),
            (&ENTRY.replace("20x6", "big"), "`big` is no size"),
            (&ENTRY.replace("*H a", "*K"), "its own stream does not"),
            (&format!("{ENTRY}{ENTRY}"), "there twice"),
        ] {
            let error = read(list).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }

    /// The list in the repository. That each difference is still there, only
    /// a run with a real xterm can say.
    #[test]
    fn the_list_in_the_repository_reads() {
        let list = read(crate::KNOWN_DIFFERENCES).unwrap();
        for entry in list {
            assert!(
                entry.why.ends_with('.') && entry.why.len() > 30,
                "[{}] has no sentence for a reason: {}",
                entry.name,
                entry.why
            );
        }
    }
}
