//! Streams that leave nothing to chance: each sequence from each kind of
//! place, each attribute and colour, each character of the line drawing set,
//! and each state through each reset. Among ten thousand random streams there
//! is none that ends a dim letter with `SGR 22`.

use crate::collect::Collected;
use crate::generate::Size;
use crate::stream::Stream;

const SIZE: Size = Size { cols: 11, rows: 5 };

/// Every cell of the screen another character, and no wrap.
const LETTERS: &str = "\x1b[1Habcdefghijk\x1b[2Hlmnopqrstuv\x1b[3HABCDEFGHIJK\x1b[4HLMNOPQRSTUV\
    \x1b[5H0123456789.\x1b[H";

/// A row that an edit can cut in the middle of a character, at each column.
const WIDE: &str = "\x1b[1Hab\x1b[2H漢字東京한x\x1b[3Hy漢字東京한\x1b[4Hcd\x1b[H";

/// What each sequence is tried under.
const STATES: [&str; 5] = ["", "\x1b[2;4r", "\x1b[2;4r\x1b[?6h", "\x1b[44m", "\x1b[4h"];

/// Where the cursor is when it comes: in the corners, above the margins,
/// inside them, and after the last column with a wrap pending.
const PLACES: [&str; 5] = ["", "\x1b[1;6H", "\x1b[3;6H", "\x1b[5;11H", "\x1b[4;11Hz"];

/// The sequences that take a number.
const FINALS: &str = "@ABCDEFGHIJKLMPSTXZ`abdefgr";
/// None, the one that some take for 1, and one past every edge.
const NUMBERS: [&str; 6] = ["", "0", "1", "2", "3", "99"];

/// Those that take none, or two.
const OTHERS: [&str; 30] = [
    "\x08",
    "\t",
    "\n",
    "\x0b",
    "\x0c",
    "\r",
    "\x7f",
    "\0",
    "\x07",
    "\x1bD",
    "\x1bE",
    "\x1bH",
    "\x1bM",
    "\x1b7",
    "\x1b8",
    "\x1bc",
    "\x1b[!p",
    "\x1b[3;4H",
    "\x1b[;4H",
    "\x1b[99;99H",
    "\x1b[2;3r",
    "\x1b[3;2r",
    "\x1b[3;99r",
    "\x1b[?6h",
    "\x1b[?6l",
    "\x1b[4l",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
];

/// What a program can change and something else must put back.
const SETTINGS: [&str; 25] = [
    "\x1b[1;3;4;5;7;8;9m",
    "\x1b[2m",
    "\x1b[31;42m",
    "\x1b(0",
    "\x1b)0\x0e",
    "\x0e",
    "\x1b[?6h",
    "\x1b[2;4r",
    "\x1b[2;4r\x1b[?6h",
    "\x1b[4h",
    "\x1b[?1h",
    "\x1b[?12h",
    "\x1b[?25l",
    "\x1b[?45h",
    "\x1b[?1000h",
    "\x1b[?1003h",
    "\x1b[?1004h",
    "\x1b[?1006h",
    "\x1b[?2004h",
    "\x1b[3 q",
    "\x1b]2;title\x1b\\",
    "\x1b[3g",
    "\x1b[4G\x1bH\r",
    "\x1b[3;4H",
    "\x1b[3;11Hz",
];

/// What puts something back, or takes to another screen.
const RESETS: [&str; 7] = [
    "\x1b8",
    "\x1bc",
    "\x1b[!p",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
];

/// Shows a state that is not asked for by itself: text at the cursor, a tab
/// stop, a scroll at the last row and one at the first, and the saved cursor.
const SHOWN: &str = "q\r\tq\x1b[99Hq\nq\x1b[Hq\x1bMq\x1b8q";

/// All of them.
pub(crate) fn tables() -> Vec<Collected> {
    let mut out = Vec::new();
    let mut add = |table: &str, size: Size, text: String| {
        out.push(Collected {
            from: format!("the table of {table}"),
            stream: Stream::cut(text.as_bytes()),
            size,
        });
    };

    let sequences: Vec<String> = FINALS
        .chars()
        .flat_map(|last| NUMBERS.map(|number| format!("\x1b[{number}{last}")))
        .chain(OTHERS.map(str::to_owned))
        .collect();
    for sequence in &sequences {
        for state in STATES {
            for place in PLACES {
                let text = format!("{LETTERS}{state}{place}{sequence}Z");
                add("sequences", SIZE, text);
            }
        }
    }

    let cuts: Vec<String> = "@PXJK"
        .chars()
        .flat_map(|last| ["", "1", "2", "3"].map(|number| format!("\x1b[{number}{last}")))
        .chain(["Z", "東"].map(str::to_owned))
        .collect();
    for cut in &cuts {
        for state in ["", "\x1b[44m", "\x1b[4h"] {
            for row in [2, 3] {
                for col in 1..=SIZE.cols {
                    let text = format!("{WIDE}{state}\x1b[{row};{col}H{cut}");
                    add("wide characters", SIZE, text);
                }
            }
        }
    }

    for parameter in 0..=110 {
        for before in ["", "\x1b[1;3;4;5;7;8;9;31;42m", "\x1b[2m"] {
            add("looks", SIZE, format!("{before}\x1b[{parameter}ma"));
        }
    }
    for first in (0..=255).step_by(16) {
        for colour in ["38;5;", "48;5;", "38:5:", "48:5:"] {
            let text: String = (first..first + 16)
                .map(|n| format!("\x1b[{colour}{n}ma"))
                .collect();
            add("colours", SIZE, text);
        }
    }
    for form in ["8;2;1;2;3", "8:2::1:2:3", "8:2:1:2:3"] {
        for kind in ["3", "4"] {
            add("colours", SIZE, format!("\x1b[{kind}{form}ma"));
        }
    }

    let printable: Vec<char> = (' '..='~').collect();
    for set in ["\x1b(0", "\x1b)0\x0e"] {
        for some in printable.chunks(usize::from(SIZE.cols)) {
            let text: String = some.iter().collect();
            add("line drawing", SIZE, format!("{set}{text}"));
        }
    }

    for setting in SETTINGS {
        for reset in RESETS {
            for text in [
                // Set and put back; set since it was saved; saved, and
                // ended since.
                format!("{setting}{reset}{SHOWN}"),
                format!("\x1b7{setting}{reset}{SHOWN}"),
                format!("{setting}\x1b7\x1b[m\x1b(B\x0f\x1b[?6l\x1b[H{reset}{SHOWN}"),
            ] {
                add("resets", SIZE, text);
            }
        }
    }

    // To xterm the `é` is an `i`, and `CSI 5 i` hands what follows to its
    // printer. The questions must arrive even so.
    add("the printer", SIZE, "\x1b[5éHx".to_owned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_hold_what_chance_left_out() {
        let all = tables();
        let holds = |what: &str| all.iter().any(|c| c.stream.quoted().contains(what));
        for what in [
            // A dim letter that SGR 22 ends, each character of the line
            // drawing set, a shift that is saved, and DCH past the edge.
            r"\033[2m\033[22ma",
            "mnopqrstuvw",
            r"\033)0\016\0337",
            r"\033[3;6H\033[99PZ",
            // The margins that DECSTR ends, and a scroll at the first row.
            r"\033[2;4r\033[!pq\r\tq\033[99Hq\nq\033[Hq\033M",
        ] {
            assert!(holds(what), "{what}");
        }
        assert!((5_000..10_000).contains(&all.len()), "{}", all.len());
    }

    /// A row that is too long would wrap, and bring a known difference into
    /// every stream.
    #[test]
    fn no_row_is_longer_than_the_screen() {
        for fill in [LETTERS, WIDE] {
            for (_, row) in fill.split("\x1b[").filter_map(|row| row.split_once('H')) {
                let columns: usize = row.chars().map(|c| 2 - usize::from(c.is_ascii())).sum();
                assert!(columns <= usize::from(SIZE.cols), "{row}");
            }
        }
    }
}
