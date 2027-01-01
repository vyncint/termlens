//! Random streams. A seed and a number always give the same stream, so a
//! failure can be had again from the two numbers it was printed with.

use crate::stream::Stream;

/// Columns and rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Size {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
}

impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.cols, self.rows)
    }
}

impl std::str::FromStr for Size {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let number = |n: &str| n.parse().ok().filter(|n| (2..=200).contains(n));
        text.split_once('x')
            .and_then(|(cols, rows)| {
                Some(Self {
                    cols: number(cols)?,
                    rows: number(rows)?,
                })
            })
            .ok_or_else(|| format!("`{text}` is no size such as 20x6"))
    }
}

/// How often each size is taken, out of 100. Most things go wrong at an
/// edge, and a small screen has more of it. It is also read back faster:
/// 80x24 costs fifteen times as much as 20x6.
const SIZES: [(u32, Size); 4] = [
    (62, Size { cols: 20, rows: 6 }),
    (25, Size { cols: 11, rows: 5 }),
    (12, Size { cols: 8, rows: 3 }),
    (1, Size { cols: 80, rows: 24 }),
];

/// What a word is about. A stream has two or three favourites, since most
/// faults are in how two things work together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    Text,
    Wide,
    Mark,
    Line,
    Move,
    Margin,
    Scroll,
    Erase,
    Edit,
    Tab,
    Look,
    Save,
    Screen,
    Reset,
    Charset,
    Mode,
    Broken,
}

/// What a stream's favourites are taken from. What is here more than once is
/// taken more often.
const FAVOURITES: [About; 22] = [
    About::Wide,
    About::Wide,
    About::Mark,
    About::Move,
    About::Margin,
    About::Margin,
    About::Margin,
    About::Scroll,
    About::Scroll,
    About::Erase,
    About::Erase,
    About::Edit,
    About::Edit,
    About::Tab,
    About::Look,
    About::Look,
    About::Save,
    About::Screen,
    About::Reset,
    About::Charset,
    About::Mode,
    About::Broken,
];

/// Every sequence a stream can hold, with a letter in braces for what
/// [`Filler::fill`] makes up each time. The list is wider than what termlens
/// carries out. At the start each word is tried, and one that termlens names
/// in `Screen::unsupported` is then left out wherever it comes up, which
/// leaves the rest of every stream as it is. So a sequence termlens learns is
/// compared from that day on.
///
/// Numbers with a colon are only in SGRs. xterm forgets those of any other
/// sequence and carries it out without them, by an oversight that its source
/// has a comment against.
const WORDS: [(About, &str); 153] = [
    (About::Text, "{w}"),
    (About::Text, "{w}"),
    (About::Text, "{W}"),
    (About::Text, "{w} {w}"),
    (About::Text, "é"),
    (About::Text, "─"),
    (About::Text, "…"),
    (About::Text, "\u{a0}"),
    (About::Wide, "東"),
    (About::Wide, "京"),
    (About::Wide, "한"),
    (About::Wide, "Ｗ"),
    (About::Wide, "😀"),
    (About::Wide, "漢字"),
    (About::Wide, "{w}東"),
    (About::Mark, "e\u{301}"),
    (About::Mark, "\u{308}"),
    (About::Mark, "x\u{323}\u{302}"),
    (About::Mark, "東\u{3099}"),
    (About::Mark, "\u{200d}"),
    (About::Mark, "\u{200b}"),
    (About::Mark, "⚠\u{fe0f}"),
    (About::Mark, "\u{fe0e}"),
    (About::Mark, "\u{ad}"),
    (About::Line, "\r"),
    (About::Line, "\n"),
    (About::Line, "\n"),
    (About::Line, "\r\n"),
    (About::Line, "\x08"),
    (About::Line, "\x0b"),
    (About::Line, "\x0c"),
    (About::Line, "\x7f"),
    (About::Line, "\0"),
    (About::Line, "\x07"),
    (About::Move, "\x1b[{n}A"),
    (About::Move, "\x1b[{n}B"),
    (About::Move, "\x1b[{n}C"),
    (About::Move, "\x1b[{n}D"),
    (About::Move, "\x1b[{n}E"),
    (About::Move, "\x1b[{n}F"),
    (About::Move, "\x1b[{c}G"),
    (About::Move, "\x1b[{c}`"),
    (About::Move, "\x1b[{r};{c}H"),
    (About::Move, "\x1b[{r};{c}H"),
    (About::Move, "\x1b[{r};{c}f"),
    (About::Move, "\x1b[{r}d"),
    (About::Move, "\x1b[{n}a"),
    (About::Move, "\x1b[{n}e"),
    (About::Margin, "\x1b[{m}r"),
    (About::Margin, "\x1b[{m}r"),
    (About::Margin, "\x1b[{m}r\x1b[?6h"),
    (About::Margin, "\x1b[?6h"),
    (About::Margin, "\x1b[?6l"),
    (About::Margin, "\x1b[?69h"),
    (About::Margin, "\x1b[?69h\x1b[{l}s"),
    (About::Margin, "\x1b[?69l"),
    (About::Scroll, "\x1b[{n}S"),
    (About::Scroll, "\x1b[{n}T"),
    (About::Scroll, "\x1b[{n}^"),
    (About::Scroll, "\x1bD"),
    (About::Scroll, "\x1bM"),
    (About::Scroll, "\x1bE"),
    (About::Scroll, "\x1b[{n}L"),
    (About::Scroll, "\x1b[{n}M"),
    (About::Scroll, "\x1b6"),
    (About::Scroll, "\x1b9"),
    (About::Scroll, "\x1b[{n} @"),
    (About::Scroll, "\x1b[{n} A"),
    (About::Erase, "\x1b[J"),
    (About::Erase, "\x1b[1J"),
    (About::Erase, "\x1b[2J"),
    (About::Erase, "\x1b[3J"),
    (About::Erase, "\x1b[K"),
    (About::Erase, "\x1b[1K"),
    (About::Erase, "\x1b[2K"),
    (About::Erase, "\x1b[{n}X"),
    (About::Erase, "\x1b[?J"),
    (About::Erase, "\x1b[?1K"),
    (About::Erase, "\x1b#8"),
    (About::Erase, "\x1b[1\"q"),
    (About::Erase, "\x1b[\"q"),
    (About::Erase, "\x1b[{r};{c};{r};{c}$z"),
    (About::Erase, "\x1b[37;{r};{c};{r};{c}$x"),
    (About::Edit, "\x1b[{n}@"),
    (About::Edit, "\x1b[{n}P"),
    (About::Edit, "\x1b[4h"),
    (About::Edit, "\x1b[4h"),
    (About::Edit, "\x1b[4l"),
    (About::Edit, "x\x1b[{n}b"),
    (About::Edit, "東\x1b[{n}b"),
    (About::Edit, "\x1b[{n}b"),
    (About::Edit, "\x1b[{n}'}"),
    (About::Edit, "\x1b[{n}'~"),
    (About::Tab, "\t"),
    (About::Tab, "\t"),
    (About::Tab, "\x1bH"),
    (About::Tab, "\x1bH"),
    (About::Tab, "\x1b[g"),
    (About::Tab, "\x1b[3g"),
    (About::Tab, "\x1b[{n}I"),
    (About::Tab, "\x1b[{n}Z"),
    (About::Tab, "\x1b[?5W"),
    (About::Look, "\x1b[{s}m"),
    (About::Look, "\x1b[{s}m"),
    (About::Look, "\x1b[{s}m"),
    (About::Look, "\x1b[{s};{s}m"),
    (About::Look, "\x1b[4{d}m"),
    (About::Look, "\x1b[4{d}m"),
    (About::Look, "\x1b[m"),
    (About::Save, "\x1b7"),
    (About::Save, "\x1b7"),
    (About::Save, "\x1b8"),
    (About::Save, "\x1b8"),
    (About::Save, "\x1b[s"),
    (About::Save, "\x1b[u"),
    (About::Save, "\x1b[?1048h"),
    (About::Save, "\x1b[?1048l"),
    (About::Screen, "\x1b[?1049h"),
    (About::Screen, "\x1b[?1049h"),
    (About::Screen, "\x1b[?1049l"),
    (About::Screen, "\x1b[?47h"),
    (About::Screen, "\x1b[?47l"),
    (About::Screen, "\x1b[?1047h"),
    (About::Screen, "\x1b[?1047l"),
    (About::Reset, "\x1bc"),
    (About::Reset, "\x1b[!p"),
    (About::Charset, "\x1b(0"),
    (About::Charset, "\x1b(B"),
    (About::Charset, "\x1b(A"),
    (About::Charset, "\x1b)0"),
    (About::Charset, "\x1b*0"),
    (About::Charset, "\x0e"),
    (About::Charset, "\x0f"),
    (About::Charset, "\x1bNq"),
    (About::Charset, "\x1bn"),
    (About::Charset, "lqk#"),
    (About::Mode, "\x1b[?{p}h"),
    (About::Mode, "\x1b[?{p}h"),
    (About::Mode, "\x1b[?{p}l"),
    (About::Mode, "\x1b[?{p};{p}h"),
    (About::Mode, "\x1b[?{p};{p}l"),
    (About::Mode, "\x1b[20h"),
    (About::Mode, "\x1b[20l"),
    (About::Mode, "\x1b[?7l"),
    (About::Mode, "\x1b[?7h"),
    (About::Mode, "\x1b[{d} q"),
    (About::Mode, "\x1b]2;{w}\x1b\\"),
    (About::Mode, "\x1b]0;{w}\x07"),
    (About::Broken, "\x1b[{n}\x18"),
    (About::Broken, "\x1b[{n}\x1b[{n}C"),
    (About::Broken, "\x1b[{n}\r{k}"),
    (About::Broken, "\x1b[{n}\n{k}"),
    (About::Broken, "\x1b[{n}\x08{k}"),
];

/// The modes `{p}` is one of.
const MODES: [u16; 14] = [
    1, 6, 9, 12, 25, 45, 47, 1000, 1002, 1003, 1004, 1006, 1049, 2004,
];

/// What `{s}` is one of.
const LOOKS: [&str; 44] = [
    "",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "21",
    "22",
    "23",
    "24",
    "25",
    "27",
    "28",
    "29",
    "31",
    "36",
    "38",
    "39",
    "41",
    "46",
    "49",
    "53",
    "55",
    "58;5;3",
    "59",
    "95",
    "104",
    "38;5;200",
    "48;5;17",
    "38;2;1;2;3",
    "48;2;250;251;252",
    "38:5:99",
    "48:2::9:8:7",
    "48:2:9:8:7",
    "4:3",
    "4:0",
    "1;31;44",
    "38;5;7;48;5;0",
    "99",
];

/// What makes visible, at the end of a stream, what it left behind unseen: a
/// pending wrap, margins, tab stops, a saved cursor, a character set.
const REVEALS: [&str; 12] = [
    "{w}",
    "X",
    "\tX",
    "\x1b8X",
    "\x1b[?1049lX",
    "\x1b[?47lX",
    "\x1b[{r};{c}HXYZ",
    "\x1b[99;99HX\nY",
    "\x1b[HX\x1bMY",
    "\x1b[?6l\x1b[99;99HX\nY",
    "\x0eq\x0fq",
    "\r\t\tX",
];

/// Numbers that look random and depend on their seed alone (splitmix64).
#[derive(Debug, Clone)]
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn new(seed: u64, stream: u64) -> Self {
        let mut mixed = Self(seed);
        let seed = mixed.next();
        Self(seed ^ stream.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `end`.
    fn below(&mut self, end: u32) -> u32 {
        // The multiplication keeps it below `end`, so nothing is cut off.
        ((u128::from(self.next()) * u128::from(end)) >> 64) as u32
    }

    fn among(&mut self, first: u16, last: u16) -> u16 {
        first + self.below(u32::from(last - first) + 1) as u16
    }

    fn one<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len() as u32) as usize]
    }

    /// Whether something that happens `percent` times in 100 does.
    fn percent(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }
}

pub(crate) struct Generator {
    /// Which of [`WORDS`] are written.
    written: [bool; WORDS.len()],
}

impl Generator {
    /// `carried_out` says whether termlens carries a stream out, or names
    /// something in it as not supported.
    pub(crate) fn new<E>(
        mut carried_out: impl FnMut(&Stream) -> Result<bool, E>,
    ) -> Result<Self, E> {
        let mut written = [true; WORDS.len()];
        for (written, (_, word)) in written.iter_mut().zip(WORDS) {
            *written = carried_out(&example(word))?;
        }
        Ok(Self { written })
    }

    /// The words that are left out.
    pub(crate) fn left_out(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .written
            .iter()
            .zip(WORDS)
            .filter(|(written, _)| !**written)
            .map(|(_, (_, word))| example(word).quoted())
            .collect();
        out.dedup();
        out
    }

    pub(crate) fn stream(&self, seed: u64, number: u64) -> (Stream, Size) {
        let mut random = Random::new(seed, number);
        let mut at = random.below(100);
        let size = SIZES
            .into_iter()
            .find(|(share, _)| {
                let here = at < *share;
                at = at.saturating_sub(*share);
                here
            })
            .expect("the shares add up to 100")
            .1;
        let mut favourites = vec![*random.one(&FAVOURITES), *random.one(&FAVOURITES)];
        if random.percent(50) {
            favourites.push(*random.one(&FAVOURITES));
        }
        let mut filler = Filler {
            random,
            size,
            letter: 0,
        };
        let mut out = Vec::new();
        // Most are short. A long one is made shorter by the program anyway,
        // but finds more things that differ at once.
        let most = *filler.random.one(&[6, 10, 16, 30]);
        for _ in 0..filler.random.among(2, most) {
            let about = match filler.random.below(100) {
                0..50 => *filler.random.one(&favourites),
                50..70 => About::Text,
                70..78 => About::Line,
                78..84 => About::Look,
                84..90 => About::Move,
                _ => *filler.random.one(&FAVOURITES),
            };
            let word = self.word(&mut filler.random, about);
            let text = filler.fill(WORDS[word].1);
            if self.written[word] {
                out.extend_from_slice(text.as_bytes());
            }
        }
        for _ in 0..filler.random.below(3) {
            let word = *filler.random.one(&REVEALS);
            out.extend_from_slice(filler.fill(word).as_bytes());
        }
        (Stream::cut(&out), size)
    }

    /// One of the words about `about`, by its place in [`WORDS`].
    fn word(&self, random: &mut Random, about: About) -> usize {
        let count = WORDS.iter().filter(|(a, _)| *a == about).count();
        let which = random.below(count as u32) as usize;
        WORDS
            .iter()
            .enumerate()
            .filter(|(_, (a, _))| *a == about)
            .nth(which)
            .expect("there are `count` of them")
            .0
    }
}

/// `word` with what it is usually written with, to ask whether termlens
/// carries it out.
fn example(word: &str) -> Stream {
    let mut out = word.to_owned();
    for (hole, text) in [
        ("{w}", "ab"),
        ("{W}", "abcdefgh"),
        ("{n}", "2"),
        ("{r}", "2"),
        ("{c}", "3"),
        ("{m}", "2;3"),
        ("{l}", "2;5"),
        ("{s}", "1"),
        ("{d}", "2"),
        ("{p}", "25"),
        ("{k}", "C"),
    ] {
        out = out.replace(hole, text);
    }
    Stream::cut(out.as_bytes())
}

struct Filler {
    random: Random,
    size: Size,
    /// How many letters the stream has. Each is another one, so that a
    /// screen says which of them went where.
    letter: u8,
}

impl Filler {
    fn fill(&mut self, word: &str) -> String {
        let Size { cols, rows } = self.size;
        let mut out = String::new();
        let mut rest = word;
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            let hole = rest[at + 1..]
                .chars()
                .next()
                .expect("a letter in the braces");
            rest = &rest[at + 3..];
            match hole {
                // Some letters, and enough of them to reach the next row.
                'w' => {
                    let count = self.random.among(1, 4);
                    self.letters(&mut out, count);
                }
                'W' => {
                    let count = self.random.among(cols / 2, cols + 3);
                    self.letters(&mut out, count);
                }
                'n' => self.count(&mut out),
                'r' => self.place(&mut out, rows),
                'c' => self.place(&mut out, cols),
                'm' => self.margins(&mut out, rows),
                'l' => self.margins(&mut out, cols),
                's' => out.push_str(self.random.one::<&str>(&LOOKS)),
                'd' => out.push(char::from(b'0' + self.random.below(8) as u8)),
                'p' => out.push_str(&self.random.one(&MODES).to_string()),
                // The end of a sequence that something came in between of.
                'k' => out.push(*self.random.one(&['A', 'C', 'D', 'H', 'J', 'K', 'P', 'm'])),
                other => unreachable!("no hole `{other}`"),
            }
        }
        out.push_str(rest);
        out
    }

    fn letters(&mut self, out: &mut String, count: u16) {
        for _ in 0..count {
            out.push(char::from(b'a' + self.letter % 26));
            self.letter = self.letter.wrapping_add(1);
        }
    }

    /// How often, or how far: mostly a little, sometimes past every edge.
    fn count(&mut self, out: &mut String) {
        let most = self.size.cols.max(self.size.rows) + 1;
        let count = match self.random.below(100) {
            0..25 => return,
            25..75 => self.random.among(1, 3),
            75..92 => self.random.among(1, most),
            92..96 => 0,
            _ => *self.random.one(&[999, 32767, 65535]),
        };
        out.push_str(&count.to_string());
    }

    /// A row or a column, counted from 1, of `last`.
    fn place(&mut self, out: &mut String, last: u16) {
        let place = match self.random.below(100) {
            0..10 => return,
            10..80 => self.random.among(1, last),
            80..90 => last,
            90..95 => last + 1,
            95..97 => 0,
            _ => 999,
        };
        out.push_str(&place.to_string());
    }

    /// The first and the last row or column of a region, `last` being the
    /// screen's.
    fn margins(&mut self, out: &mut String, last: u16) {
        let (from, to) = match self.random.below(100) {
            0..80 => {
                let from = self.random.among(1, last - 1);
                (from, self.random.among(from + 1, last))
            }
            80..85 => return,
            85..90 => (self.random.among(1, last), 0),
            // One that no terminal takes, and one that goes past the edge.
            90..95 => {
                let at = self.random.among(1, last);
                (at, at)
            }
            _ => (self.random.among(1, last - 1), last + 3),
        };
        out.push_str(&format!("{from};{to}"));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::convert::Infallible;

    use super::*;

    fn all() -> Generator {
        Generator::new(|_| Ok::<_, Infallible>(true)).unwrap()
    }

    #[test]
    fn a_seed_and_a_number_always_give_the_same_stream() {
        let generator = all();
        for number in 0..50 {
            assert_eq!(generator.stream(7, number), all().stream(7, number));
        }
        assert_ne!(generator.stream(7, 1), generator.stream(7, 2));
        assert_ne!(generator.stream(7, 1), generator.stream(8, 1));
    }

    /// The job's seeds are fixed. A change that gives other streams for them
    /// is not wrong, but it can bring up differences that the list does not
    /// have yet. Then it is seen here first, and not only in the job.
    #[test]
    fn the_streams_of_a_seed_stay_as_they_are() {
        let generator = all();
        let (stream, size) = generator.stream(1, 0);
        let first = (stream.quoted(), size.to_string());
        // FNV-1a over the first ones.
        let mut sum = 0xcbf2_9ce4_8422_2325_u64;
        for number in 0..500 {
            for byte in generator.stream(1, number).0.bytes() {
                sum = (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(
            (first.0.as_str(), first.1.as_str(), sum),
            (
                r"ab東\033[42m\033[?47h京\016q\017q\tX",
                "20x6",
                2_050_337_861_161_943_432
            )
        );
    }

    #[test]
    fn a_word_that_is_not_carried_out_is_left_out_and_nothing_else_moves() {
        let holds = |stream: &Stream, what: &[u8]| stream.0.iter().any(|p| p == what);
        let ris = b"\x1bc";
        let some = Generator::new(|s| Ok::<_, Infallible>(!holds(s, ris))).unwrap();
        assert_eq!(some.left_out(), ["\\033c"]);
        let mut without = 0;
        for number in 0..500 {
            let (mut stream, size) = all().stream(3, number);
            if holds(&stream, ris) {
                without += 1;
                stream.0.retain(|piece| piece != ris);
            }
            let (got, got_size) = some.stream(3, number);
            assert_eq!((got.bytes(), got_size), (stream.bytes(), size));
        }
        assert!(without > 10, "{without}");
    }

    /// What termlens names in `Screen::unsupported` is not compared. A sequence
    /// that it named by mistake would drop out of every stream, and the run
    /// would stay green. So these are named here. Take one out when termlens
    /// has learned it.
    #[test]
    fn only_these_words_are_left_out() {
        let generator = Generator::new(|word| {
            termlens::Terminal::builder()
                .size(20, 6)
                .args(["-c", r#"printf "$1""#, "sh", &word.quoted()])
                .spawn("sh")
                .and_then(|mut t| {
                    t.wait_exit()?;
                    Ok(t.screen().unsupported().is_empty())
                })
        })
        .unwrap();
        assert_eq!(
            generator.left_out(),
            [
                r"\000",
                r"\033[?69h",
                r"\033[?69h\033[2;5s",
                r"\033[2^",
                r"\0336",
                r"\0339",
                r"\033[2 @",
                r"\033[2 A",
                r#"\033[1"q"#,
                r"\033[2;3;2;3$z",
                r"\033[37;2;3;2;3$x",
                r"\033[2\047}",
                r"\033[2\047~",
                r"\033[?5W",
                r"\033n",
                r"\033[2\030",
            ]
        );
    }

    #[test]
    fn every_word_and_every_size_comes_up() {
        let generator = all();
        let mut endings = BTreeSet::new();
        let mut sizes = BTreeSet::new();
        for number in 0..5000 {
            let (stream, size) = generator.stream(1, number);
            sizes.insert((size.cols, size.rows));
            for piece in &stream.0 {
                if let [0x1b, b'[', .., last] = piece[..] {
                    endings.insert(char::from(last));
                }
            }
        }
        assert_eq!(sizes.len(), SIZES.len());
        for (_, word) in WORDS {
            for piece in example(word).0 {
                if let [0x1b, b'[', .., last] = piece[..] {
                    if last.is_ascii_graphic() {
                        assert!(endings.contains(&char::from(last)), "{word:?}");
                    }
                }
            }
        }
        assert_eq!(SIZES.iter().map(|(share, _)| share).sum::<u32>(), 100);
    }

    #[test]
    fn a_size_reads_as_it_is_written() {
        assert_eq!("20x6".parse(), Ok(Size { cols: 20, rows: 6 }));
        for wrong in ["20", "20x", "1x6", "20x6x1", "999x6"] {
            assert!(wrong.parse::<Size>().is_err(), "{wrong}");
        }
    }
}
