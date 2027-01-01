//! The list of known differences, `known-differences.txt`.

use crate::generate::Size;
use crate::picture::{Difference, Part};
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
    /// What is said of it, where that tells it from another difference that
    /// needs the same pieces. Empty where anything may be said.
    shows: Vec<Sentence>,
    pub(crate) why: String,
}

/// Something written with `*` for anything. A star itself is `\052` there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Like(Vec<Vec<u8>>);

impl Like {
    fn matches(&self, bytes: &[u8]) -> bool {
        let (first, rest) = self.0.split_first().expect("a split has one part");
        let Some(mut left) = bytes.strip_prefix(first.as_slice()) else {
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

/// What the comparison says, with `*` for anything and with the number of a
/// column where that follows from the screen and the stream. `<last>` is the
/// last column, `<last-1>` the one before it and `<last-2>` the next. `<last-n>`
/// is as many before it as the sequence says that the first of `needs` finds: 2
/// for `CSI 2 P`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sentence(String);

impl Sentence {
    fn read(text: &str) -> Result<Self, String> {
        let places = ["<last>", "<last-1>", "<last-2>", "<last-n>"];
        let rest = places
            .iter()
            .fold(text.to_owned(), |rest, place| rest.replace(place, ""));
        if rest.contains("<last") {
            return Err(format!("no such place in `{text}`"));
        }
        Ok(Self(text.to_owned()))
    }

    fn is(&self, says: &str, cols: u16, numbers: &[u16]) -> bool {
        let column = |before: u16| cols.saturating_sub(before).to_string();
        let text = self.0.replace("<last>", &column(0));
        let text = text.replace("<last-1>", &column(1));
        let text = text.replace("<last-2>", &column(2));
        let like = |text: &str| {
            let parts = text.split('*').map(|part| part.as_bytes().to_vec());
            Like(parts.collect()).matches(says.as_bytes())
        };
        if !text.contains("<last-n>") {
            return like(&text);
        }
        let mut each = numbers.iter();
        each.any(|n| like(&text.replace("<last-n>", &column(*n))))
    }
}

/// The number in a sequence that takes one, where none and 0 stand for 1.
fn number_in(piece: &[u8]) -> u16 {
    let digits = piece.iter().skip_while(|b| !b.is_ascii_digit());
    digits
        .take_while(|b| b.is_ascii_digit())
        .fold(0u16, |n, digit| {
            n.saturating_mul(10).saturating_add(u16::from(digit - b'0'))
        })
        .max(1)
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
    /// `<edit>`: what erases, inserts, deletes or scrolls.
    Edit,
    /// `<switch>`: from one screen to the other.
    Switch,
    /// The piece itself.
    Like(Like),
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
            "<edit>" => return Ok(Self::Edit),
            "<switch>" => return Ok(Self::Switch),
            _ if text.starts_with('<') => return Err(format!("no such pattern as `{text}`")),
            _ => {}
        }
        let parts: Result<Vec<Vec<u8>>, String> = text
            .split('*')
            .map(|part| Stream::read(part).map(|s| s.bytes()))
            .collect();
        parts.map(|parts| Self::Like(Like(parts)))
    }

    fn matches(&self, piece: &[u8]) -> bool {
        match self {
            Self::OneOf(all) => all.iter().any(|one| one.matches(piece)),
            Self::Letter => matches!(piece, [b' '..=b'~']),
            Self::Wide => crate::stream::is_wide(piece),
            Self::Mark => crate::stream::is_mark(piece),
            Self::Move => moves(piece),
            Self::Edit => edits(piece),
            Self::Switch => switches(piece),
            Self::Like(like) => like.matches(piece),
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
/// tab stops, the margins and origin mode. Line wrap is not one of them: it
/// changes what becomes of a character, and not where the cursor goes.
fn moves(piece: &[u8]) -> bool {
    match piece {
        [0x08..=0x0d] | [0x1b, b'7' | b'8' | b'D' | b'E' | b'H' | b'M'] => true,
        [0x1b, b'[', numbers @ .., last] => {
            b"ABCDEFGHIZ`adefgrsu".contains(last)
                && numbers.iter().all(|b| matches!(b, b'0'..=b'9' | b';'))
                || sets_one_of(piece, &[b"6", b"1048"])
        }
        _ => false,
    }
}

/// Whether `piece` switches one of `modes` on or off, in a list or alone.
fn sets_one_of(piece: &[u8], modes: &[&[u8]]) -> bool {
    matches!(piece, [0x1b, b'[', b'?', list @ .., b'h' | b'l']
        if list.split(|b| *b == b';').any(|mode| modes.contains(&mode)))
}

/// See [`Pattern::Edit`]. With a `?` it is one of the two erases that leave
/// what is protected.
fn edits(piece: &[u8]) -> bool {
    let (last_ones, numbers) = match piece {
        b"\x1b#8" => return true,
        [0x1b, b'[', b'?', numbers @ .., last] => (b"JK".contains(last), numbers),
        [0x1b, b'[', numbers @ .., last] => (b"@JKLMPSTX".contains(last), numbers),
        _ => return false,
    };
    last_ones && numbers.iter().all(|b| matches!(b, b'0'..=b'9' | b';'))
}

/// See [`Pattern::Switch`].
fn switches(piece: &[u8]) -> bool {
    sets_one_of(piece, &[b"47", b"1047", b"1049"])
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
    /// Whether all that differs in `part` can come from this, when `stream`
    /// shows `differences` on `size`.
    fn can_change(
        &self,
        part: Part,
        stream: &Stream,
        size: Size,
        differences: &[Difference],
    ) -> bool {
        let in_part = differences.iter().filter(|d| d.part == part);
        self.parts.contains(&part) && self.says(stream, size, in_part) && {
            let pieces: Vec<&[u8]> = stream.0.iter().map(Vec::as_slice).collect();
            each_finds_one(&self.needs, &pieces)
        }
    }

    /// Whether every piece of `stream` has its place here.
    fn names_all(&self, stream: &Stream) -> bool {
        stream.0.iter().all(|piece| {
            let mut named = self.needs.iter().chain(&self.with);
            named.any(|pattern| pattern.matches(piece))
        })
    }

    fn says<'a>(
        &self,
        stream: &Stream,
        size: Size,
        mut differences: impl Iterator<Item = &'a Difference>,
    ) -> bool {
        let first = stream.0.iter().filter(|piece| self.needs[0].matches(piece));
        let numbers: Vec<u16> = first.map(|piece| number_in(piece)).collect();
        self.shows.is_empty()
            || differences.all(|d| {
                let mut shows = self.shows.iter();
                shows.any(|sentence| sentence.is(&d.says, size.cols, &numbers))
            })
    }

    /// Whether `differences`, which its own stream shows, are still these.
    pub(crate) fn is_shown_by(&self, differences: &[Difference]) -> bool {
        let mut mine = differences.iter().filter(|d| self.parts.contains(&d.part));
        mine.clone().next().is_some() && self.says(&self.stream, self.size, &mut mine)
    }

    /// Whether this is in `stream` and can be why all of `differences` are
    /// there, whatever else the stream holds: `with` takes any piece. Then
    /// nothing would be learned from making the stream shorter.
    pub(crate) fn explains_all(
        &self,
        stream: &Stream,
        size: Size,
        differences: &[Difference],
    ) -> bool {
        let anything = Pattern::Like(Like(vec![Vec::new(), Vec::new()]));
        self.with.contains(&anything)
            && differences
                .iter()
                .all(|d| self.can_change(d.part, stream, size, differences))
    }

    /// `stream` without the pieces that bring this difference about, so that
    /// another one behind it shows. The first pattern of `needs` says which.
    pub(crate) fn taken_out_of(&self, stream: &Stream) -> Stream {
        let mut out = stream.clone();
        out.0.retain(|piece| !self.needs[0].matches(piece));
        Stream::cut(&out.bytes())
    }
}

/// Which entry of `list` is why `shortest` differs in `part`, on a screen of
/// `size`. It was made as short as it can be for that, so every piece of it
/// must be named by the entry. What differs besides must be what some entry
/// says too. That need not be the same one: a wrap that a wide character makes
/// at the last row shows two differences.
pub(crate) fn cause(
    list: &[Known],
    shortest: &Stream,
    size: Size,
    part: Part,
    differences: &[Difference],
) -> Option<usize> {
    let can = |k: &Known, part: Part| k.can_change(part, shortest, size, differences);
    let known = |part: Part| list.iter().any(|k| can(k, part));
    let cause = list
        .iter()
        .position(|k| k.names_all(shortest) && can(k, part))?;
    differences.iter().all(|d| known(d.part)).then_some(cause)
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
            // Nothing goes between two patterns that are `a|b`, and a blank
            // between two sentences that are `a | b`.
            if !value.ends_with('|') || value.ends_with(" |") {
                value.push(' ');
            }
            value.push_str(line.trim());
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| wrong("neither `key: value` nor a name in brackets"))?;
        if !["size", "stream", "parts", "needs", "with", "shows", "why"].contains(&key) {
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
        shows: field("shows")
            .map(|all| all.split(" | ").map(Sentence::read).collect())
            .unwrap_or(Ok(Vec::new()))?,
        why: field("why")?.to_owned(),
    };
    let fits = |part: Part| known.can_change(part, &known.stream, known.size, &[]);
    if !(known.names_all(&known.stream) && fits(known.parts[0])) {
        return Err("`needs` and `with` do not fit its own stream".to_owned());
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "# a comment\n\n[one]\nsize: 20x6\nstream: a\\n\\033[2;3Hb\n\
        parts: text look\nneeds: \\033[*H a\nwith: \\n|\n  \\r b\nwhy: It is\n  meant.\n";

    const SIZE: Size = Size { cols: 20, rows: 6 };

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

    fn differs(part: Part, says: &str) -> Difference {
        let says = says.to_owned();
        Difference { part, says }
    }

    /// Whether `list` knows why `shortest` differs in `part` and in nothing
    /// else.
    fn explained(list: &str, part: Part, shortest: &str) -> bool {
        let list = read(list).unwrap();
        let all = [differs(part, "so")];
        cause(&list, &stream(shortest), SIZE, part, &all).is_some()
    }

    #[test]
    fn an_entry_explains_what_has_its_part_and_all_it_needs() {
        assert!(explained(ENTRY, Part::Text, r"a\033[H"));
        assert!(explained(ENTRY, Part::Look, r"\033[17Hab\n\r"));
        assert!(!explained(ENTRY, Part::Cursor, r"a\033[H"));
        assert!(!explained(ENTRY, Part::Text, r"b\033[H"));
        let one = &read(ENTRY).unwrap()[0];
        let rest = one.taken_out_of(&stream(r"a\033[3Hb\033[H\033[K"));
        assert_eq!(rest, stream(r"ab\033[K"));
    }

    #[test]
    fn a_piece_that_is_named_nowhere_is_another_difference() {
        assert!(!explained(ENTRY, Part::Text, r"a\033[H\033[K"));
        assert!(!explained(ENTRY, Part::Text, r"xa\033[H"));
    }

    #[test]
    fn each_need_takes_a_piece_of_its_own() {
        let two = ENTRY.replace(r"needs: \033[*H a", r"needs: <letter> a \033[*H");
        assert!(explained(&two, Part::Text, r"a\033[Hb"));
        assert!(explained(&two, Part::Text, r"b\033[Ha"));
        assert!(!explained(&two, Part::Text, r"a\033[H"));
    }

    /// The entry changes text and look. Another one brings a wrap about.
    #[test]
    fn what_differs_besides_must_be_known_as_well() {
        let another = ENTRY
            .replace("[one]", "[another]")
            .replace("parts: text look", "parts: wrap")
            .replace(r"needs: \033[*H a", "needs: a")
            .replace("with: ", r"with: \033[*H ");
        let list = read(&format!("{ENTRY}\n{another}")).unwrap();
        let asked = |shortest: &str, parts: &[Part]| {
            let all: Vec<Difference> = parts.iter().map(|part| differs(*part, "so")).collect();
            cause(&list, &stream(shortest), SIZE, parts[0], &all)
        };
        assert_eq!(asked(r"a\033[H", &[Part::Text, Part::Wrap]), Some(0));
        assert_eq!(asked(r"a\033[H", &[Part::Wrap, Part::Look]), Some(1));
        assert_eq!(asked(r"a\033[H", &[Part::Text, Part::Cursor]), None);
    }

    #[test]
    fn an_entry_can_tell_what_must_be_said() {
        let list = ENTRY.replace("why: ", "shows: * is red in *, plain |\n  gone\nwhy: ");
        let list = read(&list).unwrap();
        let asked = |says: &[&str]| {
            let all: Vec<Difference> = says.iter().map(|says| differs(Part::Look, says)).collect();
            let shortest = stream(r"a\033[H");
            let known = cause(&list, &shortest, SIZE, Part::Look, &all).is_some();
            assert_eq!(list[0].is_shown_by(&all), known, "{says:?}");
            known
        };
        assert!(asked(&["row 1 is red in xterm, plain"]));
        assert!(asked(&["gone", "row 1 is red in xterm, plain"]));
        // All that is said about the part, and not one sentence of it.
        assert!(!asked(&["gone", "row 1 is blue in xterm, plain"]));
        assert!(!asked(&["row 1 is red in xterm, plainly"]));
        // Nothing differs in its parts any more.
        assert!(!list[0].is_shown_by(&[]));
        assert!(!list[0].is_shown_by(&[differs(Part::Title, "gone")]));
    }

    /// What xterm does in one column is no reason for a difference in another.
    /// Two entries without a place hid that termlens left half of a wide
    /// character standing, in any column.
    #[test]
    fn a_sentence_can_name_a_column_of_the_screen() {
        for (shows, stream, column) in [
            ("column <last>", r"\033[4h", 20),
            ("column <last-1>", r"\033[4h", 19),
            ("column <last-n>", r"\033[P", 19),
            ("column <last-n>", r"\033[0P", 19),
            ("column <last-n>", r"\033[2P", 18),
            ("column <last-n>", r"\033[2P\033[11P", 18),
            ("column <last-n>", r"\033[2P\033[11P", 9),
            ("column <last-n>", r"\033[99P", 0),
            ("column <last> | column <last-n>", r"\033[3P", 17),
            ("column <last> | column <last-n>", r"\033[3P", 20),
        ] {
            let list = format!(
                "[one]\nsize: 20x6\nstream: \\033[4h\nparts: look\n\
                 needs: \\033[*P|\\033[4h\nshows: {shows}\nwhy: So.\n"
            );
            let list = read(&list).unwrap();
            let stream = Stream::read(stream).unwrap();
            for asked in 0..=20 {
                let all = [differs(Part::Look, &format!("column {asked}"))];
                let known = cause(&list, &stream, SIZE, Part::Look, &all).is_some();
                let meant = match column {
                    18 | 9 if stream.0.len() == 2 => [18, 9].contains(&asked),
                    17 | 20 if shows.contains('|') => [17, 20].contains(&asked),
                    _ => asked == column,
                };
                assert_eq!(known, meant, "{shows}, {stream:?}: {asked}");
            }
        }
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
            // A star itself, as in the sequence that gives G2 a set.
            (r"\033\0520", r"\033*0", true),
            (r"\033\0520", r"\033(0", false),
            (r"\033*0", r"\033(0", true),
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
            ("<move>", r"\033[?1048;25l", true),
            ("<move>", r"\033[2e", true),
            ("<move>", r"\033[u", true),
            ("<move>", r"\033[4h", false),
            ("<move>", r"\033[?25h", false),
            ("<edit>", r"\033#8", true),
            ("<edit>", r"\033#3", false),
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
            (
                &ENTRY.replace("|\n  \\r b", ""),
                "do not fit its own stream",
            ),
            (
                &ENTRY.replace("*H a", "*H <big>"),
                "no such pattern as `<big>`",
            ),
            (
                &ENTRY.replace("why: ", "shows: column <last-3>\nwhy: "),
                "no such place in `column <last-3>`",
            ),
            (&format!("{ENTRY}{ENTRY}"), "there twice"),
        ] {
            let error = read(list).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }

    /// An entry that goes with any piece takes its first need out of a stream
    /// unseen. So that must be something rare, and nothing that a stream is
    /// likely to hold for another reason.
    #[test]
    fn what_goes_with_anything_needs_something_rare() {
        let list = read(crate::KNOWN_DIFFERENCES).unwrap();
        let anything = Pattern::read("*").unwrap();
        let wide: Vec<&Known> = list.iter().filter(|k| k.with.contains(&anything)).collect();
        assert!(!wide.is_empty());
        for entry in wide {
            for ordinary in [
                "a",
                "é",
                "漢",
                r"\314\201",
                r"\n",
                r"\t",
                r"\010",
                r"\016",
                r"\0337",
                r"\0338",
                r"\033M",
                r"\033H",
                r"\033(0",
                r"\033(B",
                r"\033)0",
                r"\033[H",
                r"\033[2J",
                r"\033[K",
                r"\033[P",
                r"\033[m",
                r"\033[31m",
                r"\033[4h",
                r"\033[2;3r",
                r"\033[?6h",
                r"\033[?1049h",
                r"\033[!p",
                r"\033[3b",
                r"\033]2;a\007",
            ] {
                let piece = stream(ordinary).bytes();
                assert!(
                    !entry.needs[0].matches(&piece),
                    "[{}]: {ordinary}",
                    entry.name
                );
            }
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
