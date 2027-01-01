//! The saved-screen formats stay readable (#327): every file under
//! `tests/compat/<version>/` was written by that published release, is
//! never edited, and must parse into the screen it was written from.
//!
//! Three checks per shape. The text file round-trips byte for byte — parse
//! it, render it the way it was rendered (`Display`, or `with_styles`
//! when it carries a block), compare. The JSON twin deserialises and shows
//! the same picture as the text (`Screen::diff` is empty), and re-serialises
//! to the file's own document plus the `format` field a 0.10 file lacks —
//! so every field of the out-of-band state is pinned too, not only the
//! grid. `crates/termlens-cli/tests/cli.rs` adds the fourth: `termlens
//! render --text` exits 0 on each file.
//!
//! The JSON checks need the `serde` feature; the text checks run in every
//! configuration, which is where a `cfg(feature = "serde")` mistake in the
//! parser would show.

use std::fs;
use std::path::{Path, PathBuf};

use termlens::Screen;

/// `tests/compat/`, and every version directory in it, sorted.
fn versions() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&root)
        .expect("tests/compat exists")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    assert!(
        !dirs.is_empty(),
        "no version directories under {}",
        root.display()
    );
    dirs
}

/// The six shapes every version directory carries, so a directory that is
/// missing one fails rather than silently pinning less.
const SHAPES: [&str; 6] = [
    "plain",
    "styled",
    "hidden",
    "wide",
    "masked",
    "text-of-styled",
];

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        // A checkout on Windows may have given the file CRLF endings; the
        // format is line-based and the byte comparison below must not be
        // about line endings.
        .replace("\r\n", "\n")
}

/// Parse a text file and render it back the way it was written: with the
/// `styles:` block when the file has one, plain `Display` otherwise. The
/// header's row count decides where the grid ends (#296), so "has a block"
/// is decided the same way the parser decides it — by what follows the
/// declared rows — and not by searching for the word.
fn round_trip(text: &str) -> (Screen, String) {
    let screen = Screen::parse(text).expect("a corpus file parses");
    let rows = usize::from(screen.rows());
    let after_grid = text
        .lines()
        .skip(1 + rows)
        .any(|line| !line.trim().is_empty());
    let rendered = if after_grid {
        format!("{}\n", screen.with_styles())
    } else {
        format!("{screen}\n")
    };
    (screen, rendered)
}

/// Every release has its directory, from the first one frozen on. The other
/// tests walk the directories they find, so a release commit that left the
/// new one out passed them all (#936).
#[test]
fn every_release_since_0_10_1_has_a_directory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let changelog = read(&root.join("../../CHANGELOG.md"));
    // `## [0.11.0] - 2026-09-11`, the newest first.
    let mut releases: Vec<&str> = changelog
        .lines()
        .filter_map(|line| line.strip_prefix("## [")?.split(']').next())
        .filter(|version| *version != "Unreleased")
        .collect();
    let first = releases
        .iter()
        .position(|version| *version == "0.10.1")
        .expect("CHANGELOG.md has a section for 0.10.1");
    releases.truncate(first + 1);
    releases.retain(|version| !root.join("tests/compat").join(version).is_dir());
    assert!(
        releases.is_empty(),
        "tests/compat has no directory for {releases:?}: write it and add it \
         to the commit (docs/RELEASING.md, steps 2b and 3)"
    );
}

#[test]
fn every_text_file_written_by_a_published_release_round_trips_byte_for_byte() {
    for dir in versions() {
        for shape in SHAPES {
            let path = dir.join(format!("{shape}.txt"));
            let text = read(&path);
            let (_, rendered) = round_trip(&text);
            assert_eq!(
                rendered,
                text,
                "{} does not survive parse -> render",
                path.display()
            );
        }
    }
}

#[test]
fn a_hand_edited_corpus_file_would_fail() {
    // The check above can fail: a header field, a grid character and a
    // style token each changed in memory, and each is caught.
    let dir = &versions()[0];
    let text = read(&dir.join("styled.txt"));
    let (_, rendered) = round_trip(&text);
    assert_eq!(rendered, text, "the unedited file round-trips");
    for (from, to) in [
        ("cursor: 2,17", "cursor: 2,18"),
        ("myapp", "myapq"),
        ("fg=6", "fg=7"),
    ] {
        let edited = text.replacen(from, to, 1);
        assert_ne!(edited, text, "{from} is in the file");
        let (_, rendered) = round_trip(&edited);
        assert_eq!(
            rendered, edited,
            "an edit that is itself valid still round-trips"
        );
        assert_ne!(rendered, text, "…and no longer equals the frozen file");
    }
    // An edit that breaks the format is refused rather than read as far as
    // it goes.
    let truncated = text.replacen("styles:", "style:", 1);
    let parsed = Screen::parse(&truncated);
    assert!(parsed.is_err(), "{parsed:?}");
}

#[test]
fn a_declared_size_past_the_terminal_limit_is_refused_before_allocating() {
    // 65535x65535 used to allocate 206 GB from the header alone and abort
    // (#583). A live terminal is capped at 1000 per axis, so that is the
    // largest screen any termlens wrote.
    for size in ["65535x65535", "1001x1", "1x1001"] {
        let err = Screen::parse(&format!("size: {size}  cursor: 0,0\n")).unwrap_err();
        assert!(
            matches!(&err, termlens::Error::Parse { message, line: Some(1), .. } if message.contains(size) && message.contains("1000")),
            "{err}"
        );
    }
    assert!(Screen::parse("size: 1000x1000  cursor: 0,0\n").is_ok());
}

/// The shapes the six cannot pin, because the writer no longer produces
/// them: each file was written by the published release its directory
/// names (a registry dependency on `termlens = "=<version>"`, resolving
/// vt100 0.16), and is frozen here for the reader that refused it (#643).
const EXTRA_SHAPES: [(&str, &str); 4] = [
    // `printf '\r\nabcdef'` on 6x2: the write fills the last column and
    // 0.11.1 parked the visible cursor one past it, at `1,6`.
    ("0.11.1", "pending-wrap-visible"),
    // `printf 'abcd東xy\r\nABC東'` on 8x3, then `resize(5, 3)`: vt100
    // 0.16 left the first row's `東` wide in the last column with no
    // continuation cell — the truncation case DESIGN §3 describes.
    ("0.11.6", "stranded-wide"),
    // `printf 'abcd東xyz'` on 8x2, `resize(5, 2)`, `resize(8, 2)`, then
    // `printf '\033[1;6HZyw'`: the stranded `東` is no longer in the last
    // column, and the redraw after it filled the row to the edge (#683).
    ("0.11.6", "stranded-wide-redrawn"),
    // `printf '東\033[31mabc\033[0m東x'` on 8x2, `resize(6, 2)`,
    // `resize(8, 2)`, then `printf '\033[1;7HZy\033[1;5H'`: the stranded
    // `東` is the row's second wide character, after a red span, and the
    // cursor is parked on the `c` (#782).
    ("0.11.6", "notleftmost-styled"),
];

fn extra(version: &str, shape: &str, ext: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/compat")
        .join(version)
        .join(format!("{shape}.{ext}"))
}

/// Every extra shape is a text file and its JSON twin, and the text parses
/// in every configuration, so a listed file that goes missing fails here
/// rather than shrinking what is pinned. The JSON half is read under
/// `serde`, in `json::every_extra_shape_reads_from_json_and_back_through_text`.
#[test]
fn every_extra_shape_is_a_text_file_with_its_json_twin() {
    for (version, shape) in EXTRA_SHAPES {
        let text = extra(version, shape, "txt");
        let json = extra(version, shape, "json");
        assert!(json.is_file(), "{} has no JSON twin", text.display());
        Screen::parse(&read(&text)).unwrap_or_else(|e| panic!("{}: {e}", text.display()));
    }
}

/// 0.11.1 wrote a visible cursor at `col == cols` into the text header.
/// It reads, clamped onto the last cell as the JSON reader clamps the same
/// column (#375) — so the header renders back with `1,5`, the one byte the
/// clamp moves, and everything else byte for byte. Keeping `1,6` would need
/// a cursor no grid has, which is what #401 removed.
#[test]
fn a_visible_pending_wrap_cursor_written_by_0_11_1_reads_clamped() {
    let path = extra("0.11.1", "pending-wrap-visible", "txt");
    let text = read(&path);
    assert!(
        text.starts_with("size: 6x2  cursor: 1,6\n"),
        "the frozen file really carries col == cols: {text}"
    );
    let screen = Screen::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(screen.cursor(), (1, 5, true), "clamped, visibility kept");
    assert_eq!(screen.row_text(1), "abcdef");
    let (_, rendered) = round_trip(&text);
    assert_eq!(
        rendered,
        text.replacen("cursor: 1,6", "cursor: 1,5", 1),
        "only the clamped column differs"
    );
    // The clamp is for the one column a release wrote, not for any.
    let past = text.replacen("cursor: 1,6", "cursor: 1,7", 1);
    assert!(Screen::parse(&past).is_err(), "col > cols is still refused");
}

/// 0.11.6 wrote a wide character stranded in the last column by a
/// narrowing resize. It reads as that cell — wide, no continuation — and
/// renders back byte for byte.
#[test]
fn a_wide_character_stranded_by_a_resize_in_0_11_6_round_trips() {
    let path = extra("0.11.6", "stranded-wide", "txt");
    let text = read(&path);
    let (screen, rendered) = round_trip(&text);
    assert_eq!(
        rendered,
        text,
        "{} does not survive parse -> render",
        path.display()
    );
    let stranded = screen.cell(0, 4).expect("the last column");
    assert_eq!(stranded.contents(), "東");
    assert!(stranded.is_wide(), "kept wide, as the JSON reader keeps it");
    assert_eq!(screen.row_text(0), "abcd東");
    // Only the last column strands: anything after the stranded half is
    // past the edge and still refused.
    let longer = text.replacen("abcd東", "abcd東x", 1);
    assert!(
        Screen::parse(&longer).is_err(),
        "a cell past the edge is refused"
    );
}

/// 0.11.6 wrote a stranded wide character that a later write left
/// *before* other text: the screen widened again and the program redrew
/// from the column after it, the partial redraw a `SIGWINCH` handler does.
/// Laid out two columns wide the row is one column too long, so it reads
/// with `東` as the one-column cell the JSON twin has (#683), and renders
/// back byte for byte.
#[test]
fn a_stranded_wide_character_redrawn_after_in_0_11_6_round_trips() {
    let path = extra("0.11.6", "stranded-wide-redrawn", "txt");
    let text = read(&path);
    assert!(
        text.starts_with("size: 8x2  cursor: 0,7\nabcd東Zyw\n"),
        "the frozen file really carries the row: {text}"
    );
    let (screen, rendered) = round_trip(&text);
    assert_eq!(
        rendered,
        text,
        "{} does not survive parse -> render",
        path.display()
    );
    let stranded = screen.cell(0, 4).expect("column 4");
    assert_eq!(stranded.contents(), "東");
    assert!(stranded.is_wide(), "kept wide, as the JSON reader keeps it");
    let after = screen.cell(0, 5).expect("column 5");
    assert!(!after.is_wide_continuation(), "no second half");
    assert_eq!(after.contents(), "Z");
    assert_eq!(screen.row_text(0), "abcd東Zyw");
    // Stranding is a reading for a row that does not fit, not a licence
    // for any length: one cell more is past the edge either way.
    let longer = text.replacen("abcd東Zyw", "abcd東Zywx", 1);
    assert!(
        Screen::parse(&longer).is_err(),
        "a cell past the edge is refused"
    );
}

/// 0.11.6 wrote a stranded wide character that is not the first of its
/// row: `東abc東Zy`, the second `東` cut by the resize and `Zy` redrawn
/// after it, `abc` red and the cursor on the `c`. The row needs one
/// stranded character to fit, and the reader took the leftmost — the `東`
/// in column 0, which no resize can strand, a terminal being two columns
/// wide at least — so the cells, the span and the cursor all read a
/// column left of the JSON twin's: `find("abc")` was `(0, 1)` (#782). A
/// character in the first column is now stranded only when no other
/// reading fits, and the file reads as its twin.
#[test]
fn a_stranded_wide_character_after_another_in_0_11_6_reads_as_its_twin() {
    let path = extra("0.11.6", "notleftmost-styled", "txt");
    let text = read(&path);
    assert_eq!(
        text, "size: 8x2  cursor: 0,4\n東abc東Zy\n\n\nstyles:\n0: 2-4 fg=1\n",
        "the frozen file really carries the row"
    );
    let (screen, rendered) = round_trip(&text);
    assert_eq!(rendered, text, "it renders back byte for byte");
    let first = screen.cell(0, 0).expect("column 0");
    assert!(first.is_wide(), "the first 東 is whole");
    assert!(screen.cell(0, 1).expect("column 1").is_wide_continuation());
    let stranded = screen.cell(0, 5).expect("column 5");
    assert_eq!(stranded.contents(), "東");
    assert!(stranded.is_wide(), "the second 東 is the stranded one");
    assert_eq!(screen.cell(0, 6).expect("column 6").contents(), "Z");
    assert_eq!(screen.find("abc"), Some((0, 2)));
    let red = termlens::Color::Indexed(1);
    for col in 2..=4 {
        assert_eq!(screen.cell(0, col).unwrap().style().fg, red, "column {col}");
    }
    assert_eq!(screen.cursor(), (0, 4, true));
    assert_eq!(
        screen.cell(0, 4).unwrap().contents(),
        "c",
        "the cursor is on the c"
    );

    // A row whose one candidate is in the first column still reads as it
    // did: preferring the other reading refuses nothing that read before.
    let only = Screen::parse("size: 8x1  cursor: 0,0\n東abcdefg").expect("still reads");
    assert!(only.cell(0, 0).unwrap().is_wide());
    assert_eq!(only.cell(0, 1).unwrap().contents(), "a");
}

/// 0.11.6 wrote a stranded wide character that the screen widened past and
/// nothing redrew: `abcd東xyz` on 8x2, resized to 5 and back to 8, so `東`
/// sits in column 4 without its second half and column 5 is blank. The
/// text is the same bytes as a whole `東`, which fits, and the reader takes
/// it whole, as every capture writes it. So the text file and its JSON
/// twin differ in column 5, the blank the JSON holds being the `東`'s
/// second half in the text, and `termlens diff` of the two exits 1 (#782).
/// It is not in [`EXTRA_SHAPES`], which hold one picture; this pins the
/// reading, as a known limit, and
/// `json::a_stranded_wide_character_nothing_redrew_differs_from_its_json_twin`
/// the difference.
const REWIDENED_BEFORE_0_11_7: (&str, &str) = ("0.11.6", "rewiden-noredraw");

#[test]
fn a_stranded_wide_character_nothing_redrew_in_0_11_6_reads_whole() {
    let (version, shape) = REWIDENED_BEFORE_0_11_7;
    let text = read(&extra(version, shape, "txt"));
    assert_eq!(
        text, "size: 8x2  cursor: 1,1\nabcd東\nz\n\nstyles:\n(none)\n",
        "the frozen file really carries the row"
    );
    let (screen, rendered) = round_trip(&text);
    assert_eq!(rendered, text, "it renders back byte for byte");
    assert!(screen.cell(0, 4).unwrap().is_wide(), "東 reads whole");
    assert!(screen.cell(0, 5).unwrap().is_wide_continuation());
}

/// Masking the stranded `東` in that file masks its one cell and not the
/// `Z` after it, which is no half of it (#780). A mask keeps the
/// wide-character structure: a whole wide character masks both its
/// columns, and a stranded one has one. The JSON twin is held to the same
/// in the `json` module.
#[test]
fn masking_a_stranded_wide_character_masks_its_one_cell() {
    let (screen, _) = round_trip(&read(&extra("0.11.6", "stranded-wide-redrawn", "txt")));
    masks_one_cell(&screen);
}

/// What [`masking_a_stranded_wide_character_masks_its_one_cell`] holds
/// the 0.11.6 `stranded-wide-redrawn` screen to, from either twin.
fn masks_one_cell(screen: &Screen) {
    let matched = screen.mask_matching("東", '#');
    assert_eq!(matched.row_text(0), "abcd#Zyw");
    assert_eq!(matched.find("Z"), Some((0, 5)));
    let rect = screen.mask_rect(4..5, 0..1);
    assert_eq!(rect.row_text(0), "abcd Zyw");
    assert_eq!(rect.find("Z"), Some((0, 5)));
    assert!(screen
        .diff(&rect)
        .cells()
        .all(|(row, col, ..)| (row, col) == (0, 4)));
    // A whole wide character still masks both of its columns, whichever
    // was hit.
    let whole = Screen::parse("size: 8x1  cursor: 0,0\nabcd東yw").unwrap();
    assert_eq!(whole.mask_matching("東", '#').row_text(0), "abcd##yw");
    assert_eq!(whole.mask_rect(5..6, 0..1).row_text(0), "abcd  yw");
}

/// The columns `text` takes on a terminal, for the stranded files' rows
/// and the diff's frame around them: ASCII, the frame's `│`, and the one
/// CJK character the rows hold, which is the one wide character.
fn columns(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() || ch == '│' { 1 } else { 2 })
        .sum()
}

/// `line` without its SGR runs.
fn without_sgr(line: &str) -> String {
    let mut plain = String::new();
    let mut rest = line;
    while let Some(at) = rest.find('\x1b') {
        plain.push_str(&rest[..at]);
        let end = rest[at..].find('m').expect("an SGR run ends") + at + 1;
        rest = &rest[end..];
    }
    plain.push_str(rest);
    plain
}

/// A stranded wide character is one column, and every picture of the
/// screen keeps it one (#781): the ANSI and HTML rows are as wide as the
/// screen, and the diff's frame and marker stay in their columns, for
/// both 0.11.6 files that hold one — stranded at the edge and before
/// other text. Each printed the glyph whole, two columns, and pushed the
/// rest of its row one right. The SVG already drew it in its one cell.
#[test]
fn a_stranded_wide_character_keeps_every_rendering_on_the_grid() {
    for shape in ["stranded-wide", "stranded-wide-redrawn"] {
        let (screen, _) = round_trip(&read(&extra("0.11.6", shape, "txt")));
        keeps_the_grid(shape, &screen);
    }
}

/// What [`a_stranded_wide_character_keeps_every_rendering_on_the_grid`]
/// holds a stranded screen to, from either twin.
fn keeps_the_grid(shape: &str, screen: &Screen) {
    let cols = usize::from(screen.cols());
    for line in screen.to_ansi().lines() {
        assert_eq!(columns(&without_sgr(line)), cols, "{shape} ANSI {line:?}");
    }
    let html = screen.to_html();
    let pre = &html[html.find('>').unwrap() + 1..html.rfind("</pre>").unwrap()];
    let mut text = String::new();
    let mut tag = false;
    for ch in pre.chars() {
        match ch {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => text.push(ch),
            _ => {}
        }
    }
    for line in text.lines() {
        assert_eq!(columns(line), cols, "{shape} HTML {line:?}");
    }

    // One character of the stranded row changed: before the stranded one
    // at the edge, after the one stranded mid-row. Row 0 is ASCII up to
    // there, so the character's index is its column.
    let col: usize = if shape == "stranded-wide" { 1 } else { 5 };
    let mut changed = screen.with_styles().to_string();
    let line = changed.lines().nth(1).unwrap().to_owned();
    let edited: String = line
        .chars()
        .enumerate()
        .map(|(at, ch)| if at == col { 'X' } else { ch })
        .collect();
    changed = changed.replacen(&line, &edited, 1);
    let diff = screen.diff(&Screen::parse(&changed).unwrap()).to_string();
    let mut lines = diff.lines().skip_while(|l| !l.contains('│'));
    let (text, marks) = (lines.next().unwrap(), lines.next().unwrap());
    let frame = |line: &str| -> Vec<usize> {
        line.match_indices('│')
            .map(|(at, _)| columns(&line[..at]))
            .collect()
    };
    assert_eq!(frame(text), frame(marks), "{shape}:\n{diff}");
    let caret = marks.find('^').map(|at| columns(&marks[..at]));
    assert_eq!(caret, Some(5 + col), "{shape}, under the change:\n{diff}");
}

/// `printf '⚠️\033[31mERR\033[0m ok'` on 10x2, written by the published
/// 0.11.6 (a scratch crate on `termlens = "=0.11.6"`, vt100 0.16), which
/// drew `⚠️` one column wide. It is not in [`EXTRA_SHAPES`]: that list
/// holds a text file to the picture its JSON twin shows, and this pair
/// cannot show one picture (#723).
const VS16_BEFORE_0_11_7: (&str, &str) = ("0.11.6", "vs16-styled-after");

/// A row an earlier release wrote with a one-column VS16 emoji, and room
/// after it, reads with the two-column layout 0.11.7 writes: the text is
/// the same either way, and the reader widens the emoji whenever the row
/// then fits (DESIGN §3 rule 4). So every cell after it, the `styles:`
/// span's columns and the header's cursor are one column right of where
/// 0.11.6 had them. This pins that reading, as a known limit rather than
/// a promise; the JSON half is in
/// `json::a_vs16_emoji_written_by_0_11_6_differs_from_its_json_twin`.
#[test]
fn a_vs16_emoji_written_by_0_11_6_with_room_reads_two_columns_wide() {
    let (version, shape) = VS16_BEFORE_0_11_7;
    let path = extra(version, shape, "txt");
    let text = read(&path);
    assert_eq!(
        text, "size: 10x2  cursor: 0,7\n⚠\u{fe0f}ERR ok\n\n\nstyles:\n0: 1-3 fg=1\n",
        "the frozen file really carries the row"
    );
    let (screen, rendered) = round_trip(&text);
    assert_eq!(rendered, text, "it still renders back byte for byte");

    let emoji = screen.cell(0, 0).expect("column 0");
    assert_eq!(emoji.contents(), "⚠\u{fe0f}");
    assert!(emoji.is_wide(), "widened, though 0.11.6 drew one column");
    let red = termlens::Color::Indexed(1);
    // The span `1-3` now covers the emoji's second half and `ER`; the
    // second `R`, which 0.11.6 painted red, reads default.
    let half = screen.cell(0, 1).expect("column 1");
    assert!(half.is_wide_continuation());
    assert_eq!(half.style().fg, red, "the continuation takes the span");
    for (col, ch) in [(2, "E"), (3, "R")] {
        let cell = screen.cell(0, col).expect("in the row");
        assert_eq!(
            (cell.contents(), cell.style().fg),
            (ch, red),
            "column {col}"
        );
    }
    let last_r = screen.cell(0, 4).expect("column 4");
    assert_eq!(last_r.contents(), "R");
    assert_eq!(last_r.style().fg, termlens::Color::Default, "lost its red");
    assert_eq!(screen.find("ok"), Some((0, 6)), "0.11.6 had it at 0,5");
    assert_eq!(screen.cursor(), (0, 7, true));
    assert_eq!(
        screen.cell(0, 7).expect("column 7").contents(),
        "k",
        "the cursor 0.11.6 parked after `ok` now sits on its `k`"
    );

    // A full row cannot take the wide layout, so it reads the earlier
    // way: only a row with room is read differently.
    let full = Screen::parse("size: 7x2  cursor: 0,6\n⚠\u{fe0f}ERR ok\n").expect("parses");
    assert!(!full.cell(0, 0).expect("column 0").is_wide());
    assert_eq!(full.find("ok"), Some((0, 5)));
}

#[cfg(feature = "serde")]
mod json {
    use super::*;

    #[test]
    fn a_json_size_past_the_terminal_limit_is_refused() {
        let dir = &versions()[0];
        let mut file: serde_json::Value =
            serde_json::from_str(&read(&dir.join("plain.json"))).unwrap();
        file["cols"] = serde_json::json!(65535);
        file["rows"] = serde_json::json!(65535);
        let err = serde_json::from_value::<Screen>(file).unwrap_err();
        assert!(
            err.to_string()
                .contains("65535x65535 is past the 1000-per-axis limit"),
            "{err}"
        );
    }

    #[test]
    fn every_json_twin_reads_as_the_same_picture_as_its_text() {
        for dir in versions() {
            for shape in SHAPES {
                let text_path = dir.join(format!("{shape}.txt"));
                let json_path = dir.join(format!("{shape}.json"));
                let (from_text, _) = round_trip(&read(&text_path));
                let from_json: Screen = serde_json::from_str(&read(&json_path))
                    .unwrap_or_else(|e| panic!("{}: {e}", json_path.display()));
                let diff = from_text.diff(&from_json);
                if shape == "text-of-styled" {
                    // The text format is style-blind and this shape's text
                    // was written without its block, so the JSON twin
                    // carries styles the text cannot: the same text, and a
                    // diff that is styles only.
                    assert_eq!(from_json.to_string(), from_text.to_string());
                    assert_eq!(diff.changed_rows().collect::<Vec<_>>(), [0], "{diff}");
                    assert_eq!(
                        diff.style_changes().collect::<Vec<_>>(),
                        [(0, "(none)", "0-2 fg=1")],
                        "{diff}"
                    );
                    continue;
                }
                assert!(
                    diff.is_empty(),
                    "{} and {} show different pictures:\n{diff}",
                    text_path.display(),
                    json_path.display()
                );
            }
        }
    }

    /// The whole document, not only the grid: a `Screen` read from a
    /// corpus file serialises back to that file's JSON, with the one
    /// addition every reader of a 0.10 file makes — `"format": 1`, which
    /// 0.10 did not write and which is what its shape is (#329).
    #[test]
    fn every_json_twin_re_serialises_to_itself_plus_the_format_field() {
        for dir in versions() {
            for shape in SHAPES {
                let path = dir.join(format!("{shape}.json"));
                let mut file: serde_json::Value = serde_json::from_str(&read(&path)).unwrap();
                let screen: Screen = serde_json::from_value(file.clone()).unwrap();
                let object = file.as_object_mut().expect("a JSON object");
                object.entry("format").or_insert(serde_json::json!(1));
                assert_eq!(
                    serde_json::to_value(&screen).unwrap(),
                    file,
                    "{} does not survive deserialize -> serialize",
                    path.display()
                );
            }
        }
    }

    /// `0.11.1/pending-wrap.json` was written by the published 0.11.1 from
    /// a screen whose last write filled the final column: the emulator then
    /// parked the cursor at `col == cols`, a column the grid does not have,
    /// and the JSON carried it (#401). A reader that refused that column
    /// would make a file a published release wrote unreadable — the one
    /// thing the format promise forbids — so it is clamped onto the last
    /// cell instead (#375). The six shapes cannot pin this: the writer no
    /// longer produces the column, so the file exists only for the release
    /// that did. `cli.rs::every_corpus_file_renders` holds `render --text`
    /// to it as well.
    #[test]
    fn a_pending_wrap_cursor_written_by_0_11_1_still_reads() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/0.11.1/pending-wrap.json");
        let raw = read(&path);
        let file: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let cols = file["cols"].as_u64().expect("cols");
        assert_eq!(
            file["cursor"]["col"].as_u64(),
            Some(cols),
            "the frozen file really carries col == cols"
        );
        let screen: Screen =
            serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(
            screen.cursor(),
            (0, 11, false),
            "clamped onto the last cell, visibility kept"
        );
        assert!(screen.contains("fills 12 col"), "{screen}");
        assert!(
            Screen::parse(&screen.with_styles().to_string()).is_ok(),
            "and the text it renders to parses"
        );
    }

    /// The JSON twins of [`EXTRA_SHAPES`] read, show the same picture as
    /// their text (cursor included: both readers clamp the same column),
    /// and survive JSON -> text -> parse, the path that refused the
    /// stranded character before #643.
    #[test]
    fn every_extra_shape_reads_from_json_and_back_through_text() {
        for (version, shape) in EXTRA_SHAPES {
            let json_path = extra(version, shape, "json");
            let from_json: Screen = serde_json::from_str(&read(&json_path))
                .unwrap_or_else(|e| panic!("{}: {e}", json_path.display()));
            let (from_text, _) = round_trip(&read(&extra(version, shape, "txt")));
            let diff = from_text.diff(&from_json);
            assert!(diff.is_empty(), "{}:\n{diff}", json_path.display());
            assert_eq!(from_text.cursor(), from_json.cursor(), "{shape}");
            let again = Screen::parse(&from_json.with_styles().to_string())
                .unwrap_or_else(|e| panic!("{}: JSON -> text -> parse: {e}", json_path.display()));
            assert!(from_json.diff(&again).is_empty(), "{shape}");
            assert_eq!(again.cursor(), from_json.cursor(), "{shape}");
        }
    }

    /// [`VS16_BEFORE_0_11_7`]'s JSON twin holds what 0.11.6 drew: `⚠️` in
    /// one column and `ERR` red in columns 1-3. It renders to exactly the
    /// text file, `styles:` span included, so the text cannot tell the
    /// two layouts apart, and the text file reads as a different picture
    /// (#723). The test the other extra shapes pass, an empty diff
    /// between the twins, is the one this pair fails by construction, so
    /// what it pins instead is the difference itself.
    #[test]
    fn a_vs16_emoji_written_by_0_11_6_differs_from_its_json_twin() {
        let (version, shape) = VS16_BEFORE_0_11_7;
        let json_path = extra(version, shape, "json");
        let text = read(&extra(version, shape, "txt"));
        let from_json: Screen = serde_json::from_str(&read(&json_path))
            .unwrap_or_else(|e| panic!("{}: {e}", json_path.display()));
        let emoji = from_json.cell(0, 0).expect("column 0");
        assert_eq!(emoji.contents(), "⚠\u{fe0f}");
        assert!(!emoji.is_wide(), "0.11.6 drew it one column wide");
        assert_eq!(from_json.cell(0, 1).expect("column 1").contents(), "E");
        assert_eq!(from_json.find("ok"), Some((0, 5)));
        assert_eq!(from_json.cursor(), (0, 7, true));
        assert_eq!(
            format!("{}\n", from_json.with_styles()),
            text,
            "the twins are the same bytes as text"
        );

        let (from_text, _) = round_trip(&text);
        let diff = from_text.diff(&from_json);
        assert!(!diff.is_empty(), "the reader cannot recover the layout");
        assert_eq!(diff.changed_rows().collect::<Vec<_>>(), [0], "{diff}");
        // Every cell from the emoji to the `k` moved but column 3, which
        // holds a red `R` in both. The span reads `1-3 fg=1` either way,
        // over different cells.
        let moved: Vec<u16> = diff.cells().map(|(_, col, ..)| col).collect();
        assert_eq!(moved, [0, 1, 2, 4, 5, 6, 7], "{diff}");
        assert_eq!(diff.style_changes().count(), 0, "{diff}");
        // The JSON -> text -> parse path the extra shapes survive lands
        // on the text file's reading, not the JSON's.
        let again = Screen::parse(&from_json.with_styles().to_string()).expect("parses");
        assert!(from_text.diff(&again).is_empty());
    }

    /// [`masks_one_cell`] from the JSON twin, which carries the stranded
    /// cell's flags rather than inferring them (#780).
    #[test]
    fn masking_a_stranded_wide_character_masks_its_one_cell_in_json() {
        let path = extra("0.11.6", "stranded-wide-redrawn", "json");
        let screen: Screen = serde_json::from_str(&read(&path))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        masks_one_cell(&screen);
    }

    /// [`keeps_the_grid`] from the JSON twins, which carry the stranded
    /// cells' flags (#781).
    #[test]
    fn a_stranded_wide_character_keeps_every_rendering_on_the_grid_in_json() {
        for shape in ["stranded-wide", "stranded-wide-redrawn"] {
            let path = extra("0.11.6", shape, "json");
            let screen: Screen = serde_json::from_str(&read(&path))
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            keeps_the_grid(shape, &screen);
        }
    }

    /// [`REWIDENED_BEFORE_0_11_7`]'s JSON twin holds what 0.11.6 had: `東`
    /// stranded in column 4 and an ordinary blank in column 5. The text
    /// reads it whole, so the twins differ in that one cell and nowhere
    /// else (#782).
    #[test]
    fn a_stranded_wide_character_nothing_redrew_differs_from_its_json_twin() {
        let (version, shape) = REWIDENED_BEFORE_0_11_7;
        let json_path = extra(version, shape, "json");
        let from_json: Screen = serde_json::from_str(&read(&json_path))
            .unwrap_or_else(|e| panic!("{}: {e}", json_path.display()));
        let stranded = from_json.cell(0, 4).expect("column 4");
        assert_eq!(stranded.contents(), "東");
        assert!(stranded.is_wide());
        let after = from_json.cell(0, 5).expect("column 5");
        assert!(!after.is_wide_continuation() && after.contents().is_empty());
        let text = read(&extra(version, shape, "txt"));
        assert_eq!(
            format!("{}\n", from_json.with_styles()),
            text,
            "the twins are the same bytes as text"
        );

        let (from_text, _) = round_trip(&text);
        let diff = from_text.diff(&from_json);
        let changed: Vec<(u16, u16)> = diff.cells().map(|(row, col, ..)| (row, col)).collect();
        assert_eq!(changed, [(0, 5)], "{diff}");
        assert_eq!(diff.style_changes().count(), 0, "{diff}");
        assert_eq!(from_text.cursor(), from_json.cursor());
    }

    #[test]
    fn a_0_10_json_file_has_no_format_field_and_a_0_11_one_does() {
        for dir in versions() {
            let version = dir.file_name().unwrap().to_string_lossy().into_owned();
            let file: serde_json::Value =
                serde_json::from_str(&read(&dir.join("plain.json"))).unwrap();
            // 0.10 wrote no field; every later release writes `1`.
            let one = serde_json::json!(1);
            let expected = (!version.starts_with("0.10.")).then_some(&one);
            assert_eq!(file.get("format"), expected, "{version}");
        }
    }
}

/// Writes a new version directory from *this* tree, for the release that
/// this tree is about to become (docs/RELEASING.md). Ignored: it is a tool,
/// not a check, and it is run once per release by hand —
///
/// ```sh
/// TERMLENS_WRITE_CORPUS=0.11.0 cargo test -p termlens --features serde \
///     --test compat write_corpus -- --ignored
/// ```
///
/// The shapes are the six the README lists, produced the way the 0.10.1
/// directory was (a `sh -c 'printf …; read _'` per shape, so the corpus
/// does not depend on a fixture binary that itself moves). It refuses to
/// overwrite: a directory that exists is a published release's record.
#[cfg(all(unix, feature = "serde"))]
#[test]
#[ignore = "writes tests/compat/<version>/; run by hand at release time with TERMLENS_WRITE_CORPUS set"]
fn write_corpus() -> termlens::Result<()> {
    use std::time::Duration;
    use termlens::Terminal;

    let Ok(version) = std::env::var("TERMLENS_WRITE_CORPUS") else {
        panic!("set TERMLENS_WRITE_CORPUS=<version> to write a corpus directory");
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/compat")
        .join(&version);
    assert!(
        !dir.exists(),
        "{} exists; a published release's corpus is never rewritten",
        dir.display()
    );
    fs::create_dir_all(&dir).expect("create the version directory");

    let sh = |size: (u16, u16), script: &str| -> termlens::Result<Terminal> {
        Terminal::builder()
            .size(size.0, size.1)
            .env_clear()
            .timeout(Duration::from_secs(20))
            .arg("-c")
            .arg(format!("{script}; read _"))
            .spawn("/bin/sh")
    };
    let write = |name: &str, text: String, screen: &Screen| {
        fs::write(dir.join(format!("{name}.txt")), format!("{text}\n")).expect("write text");
        let json = serde_json::to_string_pretty(screen).expect("serialize");
        fs::write(dir.join(format!("{name}.json")), format!("{json}\n")).expect("write json");
    };

    let mut t = sh((20, 4), "printf 'hello, world\\nsecond line'")?;
    t.wait_until(|s| s.contains("second line"))?;
    let s = t.screen();
    write("plain", s.to_string(), &s);

    let mut t = sh((30, 4), "printf '\\033[1;36mmyapp\\033[0m  \\033[7m> Alpha\\033[0m\\n\\033[2mnote\\033[0m \\033[3mit\\033[0m \\033[4;33mul\\033[0m \\033[5mbl\\033[0m \\033[8mhid\\033[0m \\033[9mst\\033[0m\\n\\033[48;2;30;30;46mrgb bg\\033[0m \\033[38;5;208mfg208\\033[0m DONE'")?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    write("styled", s.with_styles().to_string(), &s);

    let mut t = sh((20, 3), "printf 'cursor gone\\033[?25l'")?;
    t.wait_until(|s| s.contains("cursor gone") && !s.cursor_visible())?;
    let s = t.screen();
    write("hidden", s.with_styles().to_string(), &s);

    let mut t = sh((12, 3), "printf '東京 e\u{301} 😀!\\nabcdefghij東\\nEND'")?;
    t.wait_until(|s| s.contains("END"))?;
    let s = t.screen();
    write("wide", s.with_styles().to_string(), &s);

    let mut t = sh(
        (30, 3),
        "printf 'pw: \\033[8mhunter2\\033[28m at 12:34:56\\n\\033[1mid=\\033[0m 4711 DONE'",
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t
        .screen()
        .mask_matching("12:34:56", '▒')
        .mask_rect(4..11, 0..1);
    write("masked", s.with_styles().to_string(), &s);

    let mut t = sh((16, 2), "printf '\\033[31mred\\033[0m and plain'")?;
    t.wait_until(|s| s.contains("plain"))?;
    let s = t.screen();
    write("text-of-styled", s.to_string(), &s);
    Ok(())
}

/// A project that loads a screen with `serde_json` prints the error it gets.
/// It quotes a name it does not know, which may hold an escape.
#[cfg(feature = "serde")]
#[test]
fn an_unknown_name_is_quoted_with_its_controls_written_out() {
    let screen = Screen::parse("size: 2x1  cursor: 0,0\nab\n").unwrap();
    let good = serde_json::to_string(&screen).unwrap();
    for (name, at) in [("fg", r#""fg":"default""#), ("mouse", r#""mouse":"none""#)] {
        assert!(good.contains(at), "{good}");
        let bad = good.replacen(at, &format!(r#""{name}":"\u001b]0;title\u0007\n""#), 1);
        let error = serde_json::from_str::<Screen>(&bad).unwrap_err();
        let text = error.to_string();
        assert!(!text.contains(char::is_control), "{text:?}");
        assert!(text.contains(r"\u{1b}]0;title\u{7}\n"), "{text:?}");
        assert!(error.is_data() && error.column() > 1, "{text:?}");
    }
}
