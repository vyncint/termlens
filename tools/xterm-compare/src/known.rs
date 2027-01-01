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
    /// All that can differ by it.
    pub(crate) parts: Vec<Part>,
    /// What a stream must hold to show this difference. Each pattern takes a
    /// piece of its own.
    needs: Vec<Pattern>,
    /// What it may hold besides. In a stream that cannot be made shorter
    /// every piece counts, so one that is named nowhere is another
    /// difference.
    with: Vec<Pattern>,
    pub(crate) why: String,
}

/// Which pieces of a stream are meant.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    /// `a|b`: what one of them matches.
    OneOf(Vec<Pattern>),
    /// `<letter>`: a character of ASCII that is drawn, a blank too.
    Letter,
    /// `<wide>`: a character of two columns.
    Wide,
    /// `<mark>`: a character without a column of its own.
    Mark,
    /// `<move>`: what puts the cursor somewhere, or decides where it can go.
    Move,
    /// The piece itself, with `*` for any bytes.
    Like(Vec<Vec<u8>>),
}

impl Pattern {
    fn read(text: &str) -> Result<Self, String> {
        if text.contains('|') {
            let all: Result<Vec<Self>, String> = text.split('|').map(Self::read).collect();
            return all.map(Self::OneOf);
        }
        match text {
            "<letter>" => return Ok(Self::Letter),
            "<wide>" => return Ok(Self::Wide),
            "<mark>" => return Ok(Self::Mark),
            "<move>" => return Ok(Self::Move),
            _ if text.starts_with('<') => return Err(format!("no such pattern as `{text}`")),
            _ => {}
        }
        let parts: Result<Vec<Vec<u8>>, String> = text
            .split('*')
            .map(|part| Stream::read(part).map(|s| s.bytes()))
            .collect();
        parts.map(Self::Like)
    }

    fn matches(&self, piece: &[u8]) -> bool {
        match self {
            Self::OneOf(all) => all.iter().any(|one| one.matches(piece)),
            Self::Letter => matches!(piece, [b' '..=b'~']),
            Self::Wide => crate::stream::is_wide(piece),
            Self::Mark => std::str::from_utf8(piece)
                .is_ok_and(|text| text.chars().all(crate::stream::joins) && !text.is_empty()),
            Self::Move => moves(piece),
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

/// See [`Pattern::Move`]. Besides the motions these are the saved cursor, the
/// tab stops, the margins and origin mode.
fn moves(piece: &[u8]) -> bool {
    match piece {
        [0x08..=0x0d] | [0x1b, b'7' | b'8' | b'D' | b'E' | b'H' | b'M'] => true,
        [0x1b, b'[', numbers @ .., last] => {
            b"ABCDEFGHIZ`dfgr".contains(last)
                && numbers.iter().all(|b| matches!(b, b'0'..=b'9' | b';'))
                || matches!(piece, b"\x1b[?6h" | b"\x1b[?6l")
        }
        _ => false,
    }
}

/// Whether each of `needs` finds a piece of its own.
fn each_finds_one(needs: &[Pattern], pieces: &[&[u8]]) -> bool {
    let Some((need, others)) = needs.split_first() else {
        return true;
    };
    (0..pieces.len()).any(|at| {
        need.matches(pieces[at]) && {
            let mut left = pieces.to_vec();
            left.remove(at);
            each_finds_one(others, &left)
        }
    })
}

impl Known {
    /// Whether `stream` can differ in `part` by this.
    fn can_change(&self, part: Part, stream: &Stream) -> bool {
        self.parts.contains(&part) && {
            let pieces: Vec<&[u8]> = stream.0.iter().map(Vec::as_slice).collect();
            each_finds_one(&self.needs, &pieces)
        }
    }

    /// Whether this is why `shortest` differs in `part`. It was made as short
    /// as it can be for that part, so every piece of it must be named here.
    fn explains(&self, part: Part, shortest: &Stream) -> bool {
        self.can_change(part, shortest)
            && shortest.0.iter().all(|piece| {
                let mut named = self.needs.iter().chain(&self.with);
                named.any(|pattern| pattern.matches(piece))
            })
    }

    /// `stream` without the pieces that bring this difference about, so that
    /// another one behind it shows. The first pattern of `needs` says which.
    pub(crate) fn taken_out_of(&self, stream: &Stream) -> Stream {
        let mut out = stream.clone();
        out.0.retain(|piece| !self.needs[0].matches(piece));
        out
    }
}

/// Which entry of `list` is why `shortest` differs in `part`, for which it
/// was made as short as it can be. What `others` differ in it besides must
/// each be what an entry says too. They need not be the same one: a wrap
/// that a wide character makes at the last row shows two differences.
pub(crate) fn cause(
    list: &[Known],
    shortest: &Stream,
    part: Part,
    mut others: impl Iterator<Item = Part>,
) -> Option<usize> {
    let cause = list.iter().position(|k| k.explains(part, shortest))?;
    others
        .all(|other| list.iter().any(|k| k.can_change(other, shortest)))
        .then_some(cause)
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
        if !["size", "stream", "parts", "needs", "with", "why"].contains(&key) {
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
    let patterns = |text: &str| -> Result<Vec<Pattern>, String> {
        text.split_whitespace().map(Pattern::read).collect()
    };
    let known = Known {
        name: name.to_owned(),
        stream: Stream::read(field("stream")?)?,
        size: field("size")?.parse()?,
        parts,
        needs: patterns(field("needs")?)?,
        // Most need nothing else.
        with: patterns(field("with").unwrap_or_default())?,
        why: field("why")?.to_owned(),
    };
    if !known.explains(known.parts[0], &known.stream) {
        return Err("`needs` and `with` do not fit its own stream".to_owned());
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "# a comment\n\n[one]\nsize: 20x6\nstream: a\\n\\033[2;3Hb\n\
        parts: text look\nneeds: \\033[*H a\nwith: \\n|\\r b\nwhy: It is\n  meant.\n";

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
        assert!(one.explains(Part::Text, &stream(r"a\033[H")));
        assert!(one.explains(Part::Look, &stream(r"\033[17Hab\n\r")));
        assert!(!one.explains(Part::Cursor, &stream(r"a\033[H")));
        assert!(!one.explains(Part::Text, &stream(r"a\033[K")));
        assert!(!one.explains(Part::Text, &stream(r"b\033[H")));
        let rest = one.taken_out_of(&stream(r"a\033[3Hb\033[H\033[K"));
        assert_eq!(rest, stream(r"ab\033[K"));
    }

    /// The entry changes text and look. Another one brings a wrap about.
    #[test]
    fn what_differs_besides_must_be_known_as_well() {
        let wraps = ENTRY
            .replace("[one]", "[another]")
            .replace("parts: text look", "parts: wrap")
            .replace(r"needs: \033[*H a", "needs: a")
            .replace("with: ", r"with: \033[*H ");
        let list = read(&format!("{ENTRY}\n{wraps}")).unwrap();
        let shortest = stream(r"a\033[H");
        let asked = |others: &[Part]| cause(&list, &shortest, Part::Text, others.iter().copied());
        assert_eq!(asked(&[]), Some(0));
        assert_eq!(asked(&[Part::Look, Part::Wrap]), Some(0));
        assert_eq!(asked(&[Part::Cursor]), None);
        // Its own part is explained by every piece of it, or not at all.
        let more = stream(r"a\033[H\033[K");
        assert_eq!(cause(&list, &more, Part::Text, [].into_iter()), None);
    }

    #[test]
    fn a_piece_that_is_named_nowhere_is_another_difference() {
        let one = &read(ENTRY).unwrap()[0];
        assert!(!one.explains(Part::Text, &stream(r"a\033[H\033[K")));
        assert!(!one.explains(Part::Text, &stream(r"xa\033[H")));
    }

    #[test]
    fn each_need_takes_a_piece_of_its_own() {
        let two = ENTRY.replace(r"needs: \033[*H a", "needs: <letter> a \\033[*H");
        let two = &read(&two).unwrap()[0];
        assert!(two.explains(Part::Text, &stream(r"a\033[Hb")));
        assert!(two.explains(Part::Text, &stream(r"b\033[Ha")));
        assert!(!two.explains(Part::Text, &stream(r"a\033[H")));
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
            ("<letter>", "a", true),
            ("<letter>", " ", true),
            ("<letter>", "é", false),
            ("<letter>", r"\n", false),
            ("<mark>", r"\314\201", true),
            ("<mark>", "a", false),
            ("<move>", r"\033[2;3H", true),
            ("<move>", r"\033[H", true),
            ("<move>", r"\n", true),
            ("<move>", r"\0338", true),
            ("<move>", r"\0337", true),
            ("<move>", r"\033[2;3r", true),
            ("<move>", r"\033[3g", true),
            ("<move>", r"\033[?6h", true),
            ("<move>", r"\033[?7h", false),
            ("<move>", r"\033[3:4C", false),
            ("<move>", r"\033[2J", false),
            ("<move>", "A", false),
            (r"\033[*J|<letter>", r"\033[2J", true),
            (r"\033[*J|<letter>", "J", true),
            (r"\033[*J|<letter>", r"\033[K", false),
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
            (&ENTRY.replace("*H a", "*K"), "do not fit its own stream"),
            (&ENTRY.replace("|\\r b", ""), "do not fit its own stream"),
            (
                &ENTRY.replace("*H a", "*H <big>"),
                "no such pattern as `<big>`",
            ),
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
