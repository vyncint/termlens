//! Holds `docs/SNAPSHOT-FORMAT.md` to what termlens writes and reads (#1033).
//!
//! Each test names a rule or a row of the page, word for word, beside the
//! check of what it says. One that is added, dropped or reworded fails here
//! until the check follows it. That the screen on the page is one of `myapp` is
//! checked in `fixtures/cookbook/tests/page.rs`, which has that program.

use termlens::{Color, Error, Screen, Style};

mod common;
use common::page::{blocks, items, read, without_notes, Table};

const PAGE: &str = "docs/SNAPSHOT-FORMAT.md";

/// The screen that the page explains, without the notes.
fn example() -> String {
    without_notes(&blocks(PAGE, "## The text format", "text")[0])
}

#[track_caller]
fn parse(text: &str) -> Screen {
    Screen::parse(text).unwrap_or_else(|e| panic!("{text}\n{e}"))
}

/// What termlens writes for the screen that `text` describes.
#[track_caller]
fn written(text: &str) -> String {
    parse(text).with_styles().to_string()
}

/// The line and the reason of a refusal.
#[track_caller]
fn refused(text: &str) -> (Option<usize>, String) {
    match Screen::parse(text) {
        Err(Error::Parse { line, message, .. }) => (line, message),
        other => panic!("{text}\n{other:?}"),
    }
}

#[test]
fn the_screen_on_the_page_is_one_that_termlens_writes() {
    let example = example();
    assert_eq!(written(&example), example);
    let screen = parse(&example);
    assert_eq!(screen.size(), (30, 6));
    assert_eq!(screen.cursor(), (5, 15, true));
    assert_eq!(screen.row_text(5).trim_end(), "New task: Bread");
}

#[test]
fn every_rule_of_the_text_format() {
    let mut rules = items(PAGE, "### The rules");
    let mut rule = |text: &str| assert_eq!(rules.pop_front().as_deref(), Some(text), "{PAGE}");

    rule("The first line is the header: `size: <columns>x<rows>`, two spaces and `cursor: <row>,<column>`.");
    let screen = parse("size: 7x3  cursor: 2,5\na");
    assert_eq!((screen.cols(), screen.rows()), (7, 3));
    assert_eq!(screen.cursor(), (2, 5, true));
    let text = screen.to_string();
    assert_eq!(text.lines().next(), Some("size: 7x3  cursor: 2,5"));

    rule("Rows and columns count from 0. A place has the row first. Only the size has the columns first.");
    assert_eq!(screen.find("a"), Some((0, 0)));
    assert!(screen.cell(2, 6).is_some() && screen.cell(3, 0).is_none());

    rule("A cursor that the program has hidden is written as `cursor: hidden`.");
    let hidden = parse("size: 2x1  cursor: hidden\na");
    assert!(!hidden.cursor_visible());
    assert_eq!(hidden.to_string(), "size: 2x1  cursor: hidden\na");

    rule("Then comes the screen, one line for each row. An empty row is an empty line.");
    assert_eq!(
        parse("size: 2x4  cursor: 0,0\na\n\nb").to_string(),
        "size: 2x4  cursor: 0,0\na\n\nb\n"
    );

    rule("Blanks at the end of a row are left out.");
    assert_eq!(
        parse("size: 9x1  cursor: 0,0\n a b  \u{a0}\u{3000}").to_string(),
        "size: 9x1  cursor: 0,0\n a b"
    );

    rule("A character that takes two columns, such as `東` and most emoji, stands there once. It counts as two columns.");
    let wide = parse("size: 9x1  cursor: 0,0\n東🦀a");
    assert_eq!(wide.find("🦀"), Some((0, 2)));
    assert_eq!(wide.find("a"), Some((0, 4)));
    assert_eq!(wide.to_string(), "size: 9x1  cursor: 0,0\n東🦀a");

    rule("Colours and styles come last, behind an empty line and the line `styles:`. Each row that has any gets one line: `<row>: <columns> <words>`. More than one piece of a row is separated by `; `, as in `2: 0-4 bold; 9 reverse`.");
    let styled = "size: 10x3  cursor: 0,0\na\n\nb\n\nstyles:\n0: 1-2 fg=1\n2: 0-4 bold; 9 reverse";
    assert_eq!(written(styled), styled);

    rule("`<columns>` is the first and the last column of the piece. Both belong to it. One column alone is one number.");
    let styled = parse(styled);
    let bold = |col| styled.cell(2, col).expect("a cell").style().bold;
    assert!(bold(0) && bold(4) && !bold(5));
    assert!(styled.cell(2, 9).expect("a cell").style().reverse);

    rule("`<words>` are the words of the table below, in the order of the table.");
    let mut words: Vec<String> = Table::under(PAGE, "### The rules")
        .rows()
        .map(|row| example_of(&row[0]))
        .collect();
    words.remove(0); // one of the two for the colour of the text
    let in_order = format!(
        "size: 1x1  cursor: 0,0\na\n\nstyles:\n0: 0 {}",
        words.join(" ")
    );
    words.reverse();
    let reversed = format!(
        "size: 1x1  cursor: 0,0\na\n\nstyles:\n0: 0 {}",
        words.join(" ")
    );
    assert_eq!(written(&reversed), in_order);

    rule("What has neither a colour nor a style is not listed. If that is the whole screen, `(none)` stands under `styles:`.");
    assert_eq!(
        written("size: 2x1  cursor: 0,0\na"),
        "size: 2x1  cursor: 0,0\na\n\nstyles:\n(none)"
    );

    assert!(rules.is_empty(), "{PAGE} has more rules: {rules:?}");
}

/// The last code in a cell of a table.
fn example_of(cell: &str) -> String {
    let code = cell.split('`').nth_back(1);
    code.unwrap_or_else(|| panic!("no code in {cell}"))
        .to_owned()
}

/// Checks one row of the table with the words of the text format.
#[track_caller]
fn word(page: &mut Table, words: &[&str], meaning: &str, style: impl Fn(&Style) -> bool) {
    let codes: Vec<String> = words.iter().map(|word| format!("`{word}`")).collect();
    page.row(&[&codes.join(", "), meaning]);
    for word in words {
        let text = format!("size: 2x1  cursor: 0,0\nab\n\nstyles:\n0: 0 {word}");
        let screen = parse(&text);
        assert!(style(screen.cell(0, 0).unwrap().style()), "{word}");
        assert!(!style(screen.cell(0, 1).unwrap().style()), "{word}");
        assert_eq!(screen.with_styles().to_string(), text);
    }
}

#[test]
fn every_word_for_a_colour_or_a_style() {
    let mut page = Table::under(PAGE, "### The rules");
    let dark = Color::Rgb(0x1e, 0x1e, 0x2e);
    word(
        &mut page,
        &["fg=6"],
        "in this colour of the palette, a number from 0 to 255",
        |s| s.fg == Color::Indexed(6),
    );
    let colour = |n: u32| format!("size: 2x1  cursor: 0,0\nab\n\nstyles:\n0: 0 fg={n}");
    assert_eq!(written(&colour(255)), colour(255));
    assert!(refused(&colour(256)).1.contains("bad colour"));
    word(
        &mut page,
        &["fg=#1e1e2e"],
        "in exactly this red, green and blue, two hexadecimal digits each",
        |s| s.fg == dark,
    );
    word(
        &mut page,
        &["bg=6", "bg=#1e1e2e"],
        "on a background of this colour",
        |s| s.bg == Color::Indexed(6) || s.bg == dark,
    );
    word(&mut page, &["bold"], "bold", |s| s.bold);
    word(&mut page, &["dim"], "fainter than usual", |s| s.dim);
    word(&mut page, &["italic"], "slanted", |s| s.italic);
    word(&mut page, &["underline"], "underlined", |s| s.underline);
    word(&mut page, &["blink"], "blinking", |s| s.blink);
    word(
        &mut page,
        &["reverse"],
        "with text and background swapped, often the selected row",
        |s| s.reverse,
    );
    word(&mut page, &["conceal"], "hidden, often a password", |s| {
        s.conceal
    });
    word(&mut page, &["strikethrough"], "crossed out", |s| {
        s.strikethrough
    });
    page.end();
}

/// The command skips what stands around a screen, which its own tests check
/// with files of both kinds. The reader in the library does not.
#[test]
fn what_stands_around_a_screen_is_no_part_of_the_format() {
    let mut page = Table::under(PAGE, "### What can stand around it");
    let screen = "size: 2x1  cursor: 0,0\na\n";

    page.row(&[
        "above",
        "lines from `---` to `---`, with `source:` and `expression:`",
        "`insta`, in each `.snap` file",
    ]);
    let snap = read(
        "fixtures/cookbook/tests/recipes/snapshots/recipes__prints__list_prints_the_tasks.snap",
    );
    assert_eq!(refused(&snap).0, Some(1));
    let mut parts = snap.splitn(3, "---\n").skip(1);
    let above = parts.next().expect("the lines above the screen");
    assert!(above.contains("source: ") && above.contains("expression: "));
    parse(parts.next().expect("the screen"));

    page.row(&[
        "below",
        "one line such as `--- exited: exit code 0 ---`",
        "`termlens inspect` before 0.11",
    ]);
    assert_eq!(
        refused(&format!("{screen}--- exited: exit code 0 ---")).0,
        Some(3)
    );
    page.end();
}

#[test]
fn what_the_reader_of_the_text_accepts() {
    let mut page = Table::under(PAGE, "### Text");
    #[track_caller]
    fn same(files: &[&str], canonical: &str) {
        for file in files {
            assert_eq!(written(file), written(canonical), "{file:?}");
        }
    }
    let plain = "size: 4x2  cursor: 1,0\nab\nc";
    let bold = "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n0: 0 bold\n1: 0-1 dim italic";

    page.row(&["ends of lines", "those of Windows"]);
    same(&[&bold.replace('\n', "\r\n")], bold);

    page.row(&["the header", "other blanks, or none, between its parts"]);
    same(
        &[
            "size: 4x2 cursor: 1,0\nab\nc",
            "size: 4x2cursor:1,0\nab\nc",
            "size:  4x2\tcursor:  1,0 \nab\nc",
        ],
        plain,
    );

    page.row(&[
        "the screen",
        "fewer lines than rows, and lines shorter than the screen: the rest is blank",
    ]);
    same(
        &["size: 4x4  cursor: 1,0\nab\nc"],
        "size: 4x4  cursor: 1,0\nab  \nc   \n    \n    ",
    );

    page.row(&["before `styles:`", "more than one empty line, or none"]);
    same(
        &[
            &bold.replace("\n\nstyles", "\n\n\n \nstyles"),
            &bold.replace("\n\nstyles", "\nstyles"),
        ],
        bold,
    );

    page.row(&[
        "`styles:`",
        "rows in any order or more than once, empty lines, `(none)` beside others",
    ]);
    same(
        &[
            "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n1: 0-1 dim italic\n0: 0 bold",
            "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n1: 0 dim italic\n0: 0 bold\n1: 1 dim italic",
            "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n\n0: 0 bold\n(none)\n\n1: 0-1 dim italic\n",
        ],
        bold,
    );

    page.row(&[
        "a piece of a row",
        "`4-4` for one column, words in any order or twice. Without any word, the piece has no style",
    ]);
    same(
        &[
            "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n0: 0-0 bold\n1: 0-1 italic dim",
            "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n0: 0 bold bold; 2\n1: 0-1 dim italic",
        ],
        bold,
    );
    same(
        &["size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n0: 0 bold\n0: 0"],
        plain,
    );

    page.row(&["numbers", "`+5` and `007`, and colours in capital letters"]);
    same(
        &["size: +4x002  cursor: +1,00\nab\nc\n\nstyles:\n+0: 01-002 fg=006 bg=#1E1E2E"],
        "size: 4x2  cursor: 1,0\nab\nc\n\nstyles:\n0: 1-2 fg=6 bg=#1e1e2e",
    );
    page.end();
}

/// The two paragraphs under that table.
#[test]
fn what_the_reader_of_the_text_refuses_and_where_the_screen_ends() {
    let text = common::page::section(PAGE, "### Text").join(" ");
    assert!(text.contains("So `0: 0-1 bold; 1 italic` makes column 1 italic and not bold."));
    let later = parse("size: 2x1  cursor: 0,0\nab\n\nstyles:\n0: 0-1 bold; 1 italic");
    let style = later.cell(0, 1).unwrap().style();
    assert!(style.italic && !style.bold);

    assert!(text.contains(
        "a word that is not in the table, a row longer than the header says, a piece \
         outside of the screen, a control character, or text below the screen."
    ));
    for (file, line, reason) in [
        ("ab\n\nstyles:\n0: 0 wavy", 5, "unknown style token"),
        ("abc", 2, "wider than the 2 columns"),
        ("ab\n\nstyles:\n0: 1-2 bold", 5, "outside the grid"),
        ("ab\n\nstyles:\n1: 0 bold", 5, "outside the grid"),
        ("a\x1b", 2, "control character"),
        ("ab\nc", 3, "expected `styles:`"),
    ] {
        let (at, why) = refused(&format!("size: 2x1  cursor: 0,0\n{file}"));
        assert_eq!(at, Some(line), "{file:?}: {why}");
        assert!(why.contains(reason), "{file:?}: {why}");
    }

    assert!(text.contains("**The header says where the screen ends.**"));
    let on_the_screen = "size: 7x2  cursor: 0,0\nstyles:\n(none)\n\nstyles:\n0: 0-6 bold";
    assert_eq!(written(on_the_screen), on_the_screen);
    // The empty rows at the end are missing here, so the list is on the screen.
    let trimmed = parse("size: 12x4  cursor: 0,0\na\n\nstyles:\n0: 0 bold");
    assert_eq!(trimmed.row_text(3).trim_end(), "0: 0 bold");
    assert!(!trimmed.cell(0, 0).unwrap().style().bold);
}

/// The files are in the corpus of the releases that wrote them.
#[test]
fn files_of_older_versions() {
    let mut page = Table::under(PAGE, "## Files of older versions");
    let file = |name: &str| read(&format!("crates/termlens/tests/compat/{name}"));

    page.row(&["0.10", "The JSON has no `format`", "as format 1"]);
    assert!(!file("0.10.1/plain.json").contains("format"));
    assert!(file("0.11.0/plain.json").contains("\"format\""));

    page.row(&[
        "up to 0.11.1",
        "The cursor can stand behind the last column, where a full row leaves it",
        "on the last column",
    ]);
    let pending = file("0.11.1/pending-wrap-visible.txt");
    let (size, place) = pending.lines().next().unwrap().split_once("  ").unwrap();
    let cols = size["size: ".len()..].split('x').next().unwrap();
    assert!(place.ends_with(&format!(",{cols}")), "{size} {place}");
    let screen = parse(&pending);
    assert_eq!(screen.cursor().1, screen.cols() - 1);

    page.row(&[
        "up to 0.11.6",
        "An emoji such as `⚠️`, made of a sign and an invisible mark, took one column",
        "as two columns, if the row has room for them",
    ]);
    let emoji = parse(&file("0.11.6/vs16-styled-after.txt"));
    let (row, col) = emoji.find("⚠️").expect("the emoji");
    assert!(emoji.cell(row, col).unwrap().is_wide());
    let full = parse("size: 3x1  cursor: 0,0\n⚠️ab");
    assert!(!full.cell(0, 0).unwrap().is_wide());

    page.row(&[
        "up to 0.11.6",
        "A wide character could lose its second column when the window got narrower",
        "as it is, in the one column",
    ]);
    let stranded = parse(&file("0.11.6/stranded-wide.txt"));
    let last = stranded.cols() - 1;
    let cut = (0..stranded.rows()).find(|&row| stranded.cell(row, last).unwrap().is_wide());
    assert!(cut.is_some(), "a wide character in the last column");
    page.end();
}

#[cfg(feature = "serde")]
mod json {
    use std::fmt;

    use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
    use serde_json::{json, Value};
    use termlens::{CursorShape, MouseMode, Terminal};

    use super::*;

    /// The keys of a JSON object and their values, in the order of the text.
    struct Entries(Vec<(String, Value)>);

    impl<'de> Deserialize<'de> for Entries {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct InOrder;
            impl<'de> Visitor<'de> for InOrder {
                type Value = Entries;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                    let mut entries = Vec::new();
                    while let Some(entry) = map.next_entry()? {
                        entries.push(entry);
                    }
                    Ok(Entries(entries))
                }
            }
            deserializer.deserialize_map(InOrder)
        }
    }

    /// The keys of `object`, a part of what is serialized, in their order.
    fn keys(object: &impl serde::Serialize) -> Vec<String> {
        let text = serde_json::to_string(object).expect("it serializes");
        let entries: Entries = serde_json::from_str(&text).expect("an object");
        entries.0.into_iter().map(|(key, _)| key).collect()
    }

    /// The codes of a cell of a table.
    fn codes(cell: &str) -> Vec<String> {
        cell.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    /// The keys that the first column of `table` names.
    fn named(table: Table) -> Vec<String> {
        table.rows().flat_map(|row| codes(&row[0])).collect()
    }

    /// Reads the page's screen with one thing in its JSON changed.
    fn with(edit: impl FnOnce(&mut Value)) -> Result<Screen, String> {
        let mut document = serde_json::to_value(parse(&example())).expect("it serializes");
        edit(&mut document);
        serde_json::from_value(document).map_err(|e| e.to_string())
    }

    /// The shortened document on the page, where each `…` stands for any
    /// number of characters.
    #[test]
    fn the_shortened_json_on_the_page() {
        let squeeze = |text: &str| -> String { text.split_whitespace().collect() };
        let whole = squeeze(&serde_json::to_string(&parse(&example())).unwrap());
        let shown = squeeze(&blocks(PAGE, "## The JSON format", "text")[0]).replace(",…", "…");
        let mut rest = whole.as_str();
        for (n, part) in shown.split('…').enumerate() {
            let at = rest.find(part);
            let at =
                at.unwrap_or_else(|| panic!("{PAGE} shows {part:?}, and it is not in\n{rest}"));
            assert!(n > 0 || at == 0, "{whole}");
            rest = &rest[at + part.len()..];
        }
        assert_eq!(rest, "");
    }

    #[test]
    fn every_key_of_the_json_and_of_a_cell() {
        let screen = parse(&example());
        assert_eq!(
            named(Table::under(PAGE, "## The JSON format")),
            keys(&screen)
        );
        let document = serde_json::to_value(&screen).unwrap();
        assert_eq!(document["format"], 1);

        let cell = screen.cell(0, 0).unwrap();
        let mut page = Table::under(PAGE, "### A cell");
        let rows: Vec<Vec<String>> = page.rows().collect();
        let first: Vec<String> = rows.iter().flat_map(|row| codes(&row[0])).collect();
        assert_eq!(first, keys(cell));

        page.row(&[
            "`contents`",
            "one character, with its accents. `\"\"` where nothing was written, or where it was cleared",
        ]);
        let accents = parse("size: 3x1  cursor: 0,0\ne\u{301} ");
        let contents = |col| json!(accents.cell(0, col).unwrap().contents());
        assert_eq!((contents(0), contents(2)), (json!("e\u{301}"), json!("")));

        // The colours and attributes, in their order, and nothing else.
        let style = page.next();
        let named: Vec<String> = codes(&style[1])
            .into_iter()
            .filter(|code| !matches!(code.as_str(), "true" | "false"))
            .collect();
        assert_eq!(named, keys(cell.style()));

        page.row(&[
            "`wide`",
            "`true` for a character that takes this column and the next one",
        ]);
        page.row(&[
            "`wide_continuation`",
            "`true` for that next column. Its `contents` is `\"\"`",
        ]);
        let wide = serde_json::to_value(parse("size: 3x1  cursor: 0,0\n東a")).unwrap();
        let cell = |col: usize| wide["cells"][0][col].clone();
        assert_eq!(cell(0)["wide"], true);
        assert_eq!(cell(1)["wide_continuation"], true);
        assert_eq!(cell(1)["contents"], "");
        assert_eq!(cell(2)["wide"], false);
        assert_eq!(cell(2)["wide_continuation"], false);
        page.end();

        let text = common::page::section(PAGE, "### A cell").join(" ");
        let colours = [
            (Color::Default, r#""default""#),
            (Color::Indexed(6), r#"{"indexed": 6}"#),
            (Color::Rgb(30, 30, 46), r#"{"rgb": [30, 30, 46]}"#),
        ];
        for (colour, shown) in colours {
            assert!(text.contains(&format!("`{shown}`")), "{shown}");
            assert_eq!(serde_json::from_str::<Value>(shown).unwrap(), json!(colour));
        }
    }

    /// A program that leaves a trace in each part of the state.
    const BUSY: &[&str] = &[
        // Five rows on a screen of four: the first goes into the history.
        "one\ntwo\nthree\nfour\nfive",
        "--raw",
        concat!(
            r"\e]0;a title\a\e[?1049h\e[H\e[?2004h\e[?1h\e[?1000h\e[?1002h\e[?1004h\a\eg",
            r"\e]52;c;Y29waWVk\a\e[5 q\e]8;id=x;https://example.com\alink\e]8;;\a",
            r"\eP0;1q#0;2;0;0;0~\e\\\e_Ga=T,t=d,f=24,s=1,v=1;AAAA\e\\",
            r"\e[?2026h\e[?2026l",
        ),
        // More sequences that nobody carries out than are kept, and a line
        // that goes on in the next row.
        "--raw",
        r"\e[21h\e[22h\e[23h\e[24h\e[25h\e[26h\e[27h\e[28h\e[29h\e[30h\e[31h\e[32h",
        "--raw",
        r"\e[33h\e[34h\e[35h\e[36h\e[37h\e[38h\e[39h\e[40h\e[41h\e[42h\e[43h\e[44h\e[45h",
        "--raw",
        r"\e[46h\e[47h\e[48h\e[49h\e[50h\e[51h\e[52h\e[53h\e[54h\e[55h\e[56h",
        "--raw",
        r"\e[3;1Ha line of more than twenty columns\e[4h\e[?7lREADY",
        "--wait",
    ];

    fn spawn(steps: &[&str]) -> termlens::Result<Terminal> {
        let builder = Terminal::builder().size(20, 4).scrollback_styles(true);
        common::spawn_emit(builder, steps)
    }

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console drops some of this state and sets some itself: pictures, unsupported sequences, focus reporting (#149)"
    )]
    fn every_key_of_the_state() -> termlens::Result<()> {
        let new = common::spawn_emit(Terminal::builder().size(20, 4), &["--wait"])?;
        let mut busy = spawn(BUSY)?;
        busy.wait_until(|s| s.contains("READY"))?;
        let (new, s) = (new.screen(), busy.screen());

        let state = |screen: &Screen| -> Vec<(String, Value)> {
            let text = serde_json::to_string(screen).expect("it serializes");
            let mut document: Entries = serde_json::from_str(&text).expect("an object");
            let (key, _) = document.0.pop().expect("the state is the last key");
            assert_eq!(key, "state");
            let at = text.find(r#""state":"#).expect("the state") + r#""state":"#.len();
            let state: Entries =
                serde_json::from_str(&text[at..text.len() - 1]).expect("an object");
            state.0
        };
        let mut first = state(&new).into_iter();
        let mut after = state(&s).into_iter();
        let mut page = Table::nth_under(PAGE, "### The state", 0);
        const NOT_THERE: &str = "not there";
        // What the page says of a key, what the key has on each of the two
        // screens, and what the method says of the second.
        let mut row = |key: &str, at_first: &str, what: &str, methods: &[&str], now: Value| {
            let methods: Vec<String> = methods.iter().map(|m| format!("`{m}`")).collect();
            let value = match at_first {
                NOT_THERE => NOT_THERE.to_owned(),
                value => format!("`{value}`"),
            };
            page.row(&[&format!("`{key}`"), &value, what, &methods.join(", ")]);
            if at_first != NOT_THERE {
                // Four rows, and the page shows the first of them.
                let at_first = at_first.replace('…', "false, false, false");
                let at_first: Value = serde_json::from_str(&at_first).expect("JSON");
                assert_eq!(first.next(), Some((key.to_owned(), at_first.clone())));
                assert_ne!(now, at_first, "the program left no trace in {key}");
            }
            assert_eq!(after.next(), Some((key.to_owned(), now)));
        };

        row(
            "title",
            r#""""#,
            "the title of the window",
            &["title"],
            json!(s.title()),
        );
        row(
            "alternate_screen",
            "false",
            "whether the program draws on the second page, as full-screen programs do",
            &["alternate_screen"],
            json!(s.alternate_screen()),
        );
        row(
            "bracketed_paste",
            "false",
            "whether pasted text is marked as pasted",
            &["bracketed_paste"],
            json!(s.bracketed_paste()),
        );
        row(
            "application_cursor",
            "false",
            "whether the arrow keys are sent in their second form",
            &["application_cursor"],
            json!(s.application_cursor()),
        );
        row(
            "mouse",
            r#""none""#,
            r#"what the mouse reports: `"press"`, `"press_release"`, `"button_motion"` or `"any_motion"`"#,
            &["mouse_mode"],
            json!(s.mouse_mode()),
        );
        row(
            "mouse_modes",
            "0",
            "all that the program asked for, added up: 1, 2, 4 and 8 for the four above",
            &["mouse_modes"],
            json!(s.mouse_modes()),
        );
        let clipboard = s.clipboard().expect("something was copied");
        row(
            "clipboard",
            "null",
            "what the program copied last: `targets` and `text`",
            &["clipboard"],
            json!({"targets": clipboard.targets(), "text": clipboard.text()}),
        );
        row(
            "bells",
            "0",
            "how often the bell rang",
            &["bells"],
            json!(s.bells()),
        );
        row(
            "focus_events",
            "false",
            "whether the program is told when the window gets the focus",
            &["focus_events"],
            json!(s.focus_events()),
        );
        assert_eq!(s.cursor_shape(), CursorShape::Bar);
        assert_eq!(s.cursor_blink(), Some(true));
        row(
            "cursor_style",
            "null",
            "the shape of the cursor and its blinking, a number from 0 to 8",
            &["cursor_shape", "cursor_blink"],
            json!(5),
        );
        let link = &s.links()[0];
        row(
            "links",
            "[]",
            "the last links, 64 at most: `uri`, `id`, `label` and `closed`",
            &["links"],
            json!([{"uri": link.uri(), "id": link.id(), "label": link.label(), "closed": link.closed()}]),
        );
        row(
            "graphics",
            r#"{"counts":{"kitty":0,"sixel":0,"deletes":0,"bytes":0},"payloads":[]}"#,
            "the images",
            &["graphics"],
            json!(s.graphics()),
        );
        row(
            "repaints",
            "0",
            "how many pictures the program has drawn as a whole, marked with a begin and an end",
            &["repaints"],
            json!(s.repaints()),
        );
        row(
            "scrollback",
            "[]",
            "the rows that left the screen at the top, as text, oldest first",
            &["scrollback_text"],
            json!(s.scrollback_text().lines().collect::<Vec<_>>()),
        );
        let cells: Vec<Value> = (0..20)
            .map(|col| json!(s.scrollback_cell(0, col)))
            .collect();
        row(
            "scrollback_cells",
            "null",
            "the same rows as cells, with `scrollback_styles(true)`",
            &["scrollback_cell"],
            json!([cells]),
        );
        let wrapped: Vec<bool> = (0..s.rows()).map(|row| s.row_wrapped(row)).collect();
        row(
            "wrapped",
            "[false, …]",
            "for each row, whether its line goes on in the next row",
            &["row_wrapped"],
            json!(wrapped),
        );
        row(
            "insert_mode",
            "false",
            "whether a character moves the rest of the row instead of replacing it",
            &["insert_mode"],
            json!(s.insert_mode()),
        );
        assert!(!s.line_wrap());
        row(
            "line_wrap",
            NOT_THERE,
            "only if it is `false`: what is too long for its row is cut off, and does not go on in the next row",
            &["line_wrap"],
            json!(s.line_wrap()),
        );
        assert_eq!(s.unsupported().len(), 32);
        row(
            "unsupported",
            "[]",
            "the sequences that asked for something termlens does not have, 32 at most",
            &["unsupported"],
            json!(s.unsupported().iter().collect::<Vec<_>>()),
        );
        row(
            "unsupported_overflow",
            "0",
            "how many more there were",
            &["unsupported().overflow"],
            json!(s.unsupported().overflow()),
        );
        row(
            "visual_bells",
            "0",
            "how often the program made the screen flash instead",
            &["visual_bells"],
            json!(s.visual_bells()),
        );
        page.end();
        assert_eq!((first.next(), after.next()), (None, None));

        // What stands for the modes in the two rows about the mouse.
        for (mode, name, bit) in [
            (MouseMode::Press, "press", 1),
            (MouseMode::PressRelease, "press_release", 2),
            (MouseMode::ButtonMotion, "button_motion", 4),
            (MouseMode::AnyMotion, "any_motion", 8),
        ] {
            assert_eq!(json!(mode), name);
            let read = with(|document| document["state"]["mouse_modes"] = json!(bit)).unwrap();
            assert_eq!(read.mouse_modes().iter().collect::<Vec<_>>(), [mode]);
        }
        Ok(())
    }

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn every_key_of_an_image() -> termlens::Result<()> {
        let mut t = spawn(BUSY)?;
        t.wait_until(|s| s.contains("READY"))?;
        let screen = t.screen();
        let graphics = screen.graphics();
        let [sixel, kitty] = graphics.payloads() else {
            panic!("two images: {graphics:?}");
        };
        let page = Table::nth_under(PAGE, "### The state", 1);
        let rows: Vec<Vec<String>> = page.rows().collect();
        let first: Vec<String> = rows.iter().flat_map(|row| codes(&row[0])).collect();
        // The last key is there only where it is not 0.
        assert_eq!(first, keys(sixel));
        assert_eq!(first[..first.len() - 1], keys(kitty)[..]);

        // Each value that a row names is one that a reader knows, and a value
        // that no row names is refused, with the names that there are.
        let read = |key: &str, value: Value| {
            let mut document = serde_json::to_value(&screen).unwrap();
            document["state"]["graphics"]["payloads"][0][key] = value;
            serde_json::from_value::<Screen>(document).map_err(|e| e.to_string())
        };
        for row in &rows[..5] {
            let key = codes(&row[0]).remove(0);
            if key == "compressed" {
                continue;
            }
            let refusal = read(&key, json!("nothing")).unwrap_err();
            for value in codes(&row[1]) {
                let value: Value = serde_json::from_str(&value).expect("JSON");
                read(&key, value.clone()).unwrap_or_else(|e| panic!("{key} {value}: {e}"));
                let name = match &value {
                    Value::Object(other) => other.keys().next().unwrap().clone(),
                    Value::Null => continue,
                    name => name.as_str().expect("a name").to_owned(),
                };
                assert!(refusal.contains(&format!("`{name}`")), "{refusal}");
            }
            let known = refusal.split("expected one of ").nth(1);
            let known = codes(known.unwrap_or_else(|| refusal.split("expected ").nth(1).unwrap()));
            for name in known {
                // `"direct"` is read as well as `"Direct"`.
                let named = row[1].contains(&format!("\"{name}\""))
                    || (key == "transmission" && name.chars().all(|c| !c.is_uppercase()));
                assert!(named, "{PAGE} does not name {name:?} for {key}");
            }
        }

        let value = |payload: &termlens::GraphicsPayload| serde_json::to_value(payload).unwrap();
        let (sixel, kitty) = (value(sixel), value(kitty));
        assert_eq!(
            (&sixel["protocol"], &kitty["protocol"]),
            (&json!("sixel"), &json!("kitty"))
        );
        assert_eq!(
            (&sixel["transmission"], &kitty["transmission"]),
            (&Value::Null, &json!("Direct"))
        );
        assert_eq!(
            (&kitty["size"], &kitty["data"]),
            (&json!([1, 1]), &json!(b"AAAA"))
        );
        assert_eq!(sixel["at"], json!([0, 4]));
        Ok(())
    }

    #[test]
    fn what_the_reader_of_the_json_accepts() {
        let mut page = Table::under(PAGE, "### JSON");
        const REFUSED: &str = "refuses the file";

        page.row(&[
            "a key that it does not know, in a cell or a style",
            "refuses the file, and names the key: the picture would not be complete",
        ]);
        for part in ["/cells/0/0", "/cells/0/0/style"] {
            let error = with(|d| d.pointer_mut(part).unwrap()["glow"] = json!(true)).unwrap_err();
            assert!(error.contains("`glow`"), "{error}");
        }

        page.row(&["such a key in `state` or beside it", "skips it"]);
        let original = with(|_| {}).unwrap();
        for part in ["/state", ""] {
            let read = with(|d| d.pointer_mut(part).unwrap()["glow"] = json!(true));
            assert_eq!(read.as_ref(), Ok(&original));
        }

        page.row(&[
            "another number of rows or cells than the header says",
            REFUSED,
        ]);
        let cells = |d: &mut Value| d["cells"].as_array_mut().unwrap().clone();
        with(|d| d["cells"].as_array_mut().unwrap().truncate(5)).unwrap_err();
        with(|d| {
            let more = cells(d)[0].clone();
            d["cells"].as_array_mut().unwrap().push(more);
        })
        .unwrap_err();
        with(|d| d["cells"][1].as_array_mut().unwrap().truncate(29)).unwrap_err();

        let first = |cell: Value| {
            with(|d| {
                for (key, value) in cell.as_object().unwrap() {
                    d["cells"][0][0][key] = value.clone();
                }
            })
        };
        page.row(&["a control character in a cell", REFUSED]);
        first(json!({"contents": "\u{1b}"})).unwrap_err();

        page.row(&[
            "more than one letter, digit or sign of ASCII in a cell",
            REFUSED,
        ]);
        for contents in ["ab", "a1", "a!", "é!"] {
            first(json!({ "contents": contents })).unwrap_err();
        }
        first(json!({"contents": "e\u{301}"})).unwrap();

        page.row(&[
            "`wide` at an empty cell, or at one of these characters",
            REFUSED,
        ]);
        first(json!({"contents": "", "wide": true})).unwrap_err();
        first(json!({"contents": "T", "wide": true})).unwrap_err();

        page.row(&[
            "`wide_continuation` at a cell with text, or not behind a `wide` one",
            REFUSED,
        ]);
        let second = |contents: &str, before: &str| {
            with(|d| {
                d["cells"][0][0]["contents"] = json!(before);
                d["cells"][0][0]["wide"] = json!(before == "東");
                d["cells"][0][1]["contents"] = json!(contents);
                d["cells"][0][1]["wide_continuation"] = json!(true);
            })
        };
        second("", "東").unwrap();
        second("a", "東").unwrap_err();
        second("", "T").unwrap_err();

        page.row(&[
            "a `wide` character without its second column",
            "reads it, see below",
        ]);
        first(json!({"contents": "東", "wide": true})).unwrap();

        page.row(&["more than 64 links or 32 unsupported sequences", REFUSED]);
        let link = json!({"uri": "u", "id": null, "label": "l", "closed": true});
        for (key, one, most) in [("links", link, 64), ("unsupported", json!("^[[2h"), 32)] {
            with(|d| d["state"][key] = vec![one.clone(); most].into()).unwrap();
            with(|d| d["state"][key] = vec![one.clone(); most + 1].into()).unwrap_err();
        }

        page.row(&[
            "a row of the history with more than 1000 cells, or more than 22,000 bytes of text",
            REFUSED,
        ]);
        for (length, fits) in [(22_000, true), (22_001, false)] {
            let read = with(|d| d["state"]["scrollback"] = json!(["a".repeat(length)]));
            assert_eq!(read.is_ok(), fits, "{length} bytes");
        }
        for (length, fits) in [(1000, true), (1001, false)] {
            let read = with(|d| {
                let cell = d["cells"][0][0].clone();
                d["state"]["scrollback"] = json!([""]);
                d["state"]["scrollback_cells"] = json!([vec![cell; length]]);
            });
            assert_eq!(read.is_ok(), fits, "{length} cells");
        }
        page.end();
    }

    /// The tables of the text and of the JSON agree about the keys of 0.10.
    #[test]
    fn a_file_without_a_number_is_format_1() {
        let read = with(|d| drop(d.as_object_mut().unwrap().remove("format")));
        assert_eq!(read.unwrap(), parse(&example()));
        let error = with(|d| d["format"] = json!(2)).unwrap_err();
        assert!(error.contains("format 2"), "{error}");
        for size in [0, 1001] {
            let error = with(|d| d["cols"] = json!(size)).unwrap_err();
            assert!(!error.is_empty());
        }
        let hidden = with(|d| d["cursor"]["visible"] = json!(false)).unwrap();
        assert_eq!(hidden.cursor(), (5, 15, false));
    }
}
