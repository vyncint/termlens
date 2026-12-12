//! `find_all`, the `regex` feature's matches and waits, and the grid-aware
//! masks (#264, #245, #250).

use std::time::{Duration, Instant};

use termlens::{Color, Key, Screen, Terminal};

mod common;

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(
        Terminal::builder()
            .size(40, 6)
            .timeout(Duration::from_secs(10)),
        steps,
    )
}

#[test]
fn find_all_returns_every_match_in_reading_order() -> termlens::Result<()> {
    let mut t = emit(&["item one\nitem two\n  item three\nDONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert_eq!(s.find_all("item"), [(0, 0), (1, 0), (2, 2)], "{s}");
    assert_eq!(
        s.find("item"),
        Some((0, 0)),
        "find is the first of the same scan"
    );
    assert_eq!(s.find_all("item").len(), 3);
    assert!(s.find_all("nowhere").is_empty());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Matches do not overlap, a match after a wide character reports the real
/// column, and a multi-row needle is found wherever `contains` is true.
#[test]
fn find_all_does_not_overlap_and_keeps_real_columns() -> termlens::Result<()> {
    let mut t = emit(&["aaaa 汉ab ab\nx\nab\nx\nDONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert_eq!(s.find_all("aa"), [(0, 0), (0, 2)], "non-overlapping: {s}");
    // `ab` twice on row 0 — the first straight after the two-column 汉 —
    // then once on row 2.
    assert_eq!(s.find_all("ab"), [(0, 7), (0, 10), (2, 0)], "{s}");
    assert_eq!(
        s.find_all("ab\nx"),
        [(0, 10), (2, 0)],
        "multi-row, twice: {s}"
    );
    assert!(s.contains("ab\nx"));
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A multi-row match does not start in a cell the previous one used (#670).
/// The scan resumed on the previous match's last row and took any match
/// starting there, so on four rows of `a`, `"a\na"` was three matches, each
/// sharing a cell with the next — while the rustdoc said matches do not
/// overlap.
#[test]
fn a_multi_row_match_does_not_start_in_a_cell_the_previous_one_used() -> termlens::Result<()> {
    let s = Screen::parse("size: 3x4  cursor: 0,0\na\na\na\na")?;
    assert_eq!(s.find_all("a\na"), [(0, 0), (2, 0)]);
    assert_eq!(
        s.find("a\na"),
        Some((0, 0)),
        "find is the first of the scan"
    );
    // Three rows tall: the second match may not start on row 2, the first
    // one's last row, so it starts on row 3.
    let s = Screen::parse("size: 3x6  cursor: 0,0\na\na\na\na\na\na")?;
    assert_eq!(s.find_all("a\na\na"), [(0, 0), (3, 0)]);
    Ok(())
}

/// The row a match ends on is not spent whole: the next match may start on
/// it, to the right of what the first used. On `xxxa`, `axxxa`, `axxx`, row
/// 1's first `a` ends one match and its last `a` starts the next, sharing
/// the row and no cell. This is what a fix that resumed below the match
/// would lose.
#[test]
fn a_multi_row_match_may_start_on_the_row_the_previous_one_ended() -> termlens::Result<()> {
    let s = Screen::parse("size: 5x3  cursor: 0,0\nxxxa\naxxxa\naxxx")?;
    assert_eq!(s.find_all("a\na"), [(0, 3), (1, 4)]);
    assert_eq!(s.mask_matching("a\na", '#').text(), "xxx#\n#xxx#\n#xxx");
    Ok(())
}

/// The cells are compared in grid columns, so a wide character a match used
/// is used in both of its columns (#670). `東東` ending one match leaves no
/// room on its row for a match whose first `東` is the row's second; a count
/// of characters (two) would have taken it as starting after the first
/// match's end. To the right of a used wide character, a match does start.
#[test]
fn a_wide_character_a_match_used_is_used_in_both_its_columns() -> termlens::Result<()> {
    let s = Screen::parse("size: 4x3  cursor: 0,0\na東\n東東\n東東")?;
    assert_eq!(s.find_all("東\n東東"), [(0, 1)]);
    let s = Screen::parse("size: 6x3  cursor: 0,0\na東\n東x東\n東")?;
    assert_eq!(s.find_all("東\n東"), [(0, 1), (1, 3)]);
    Ok(())
}

/// `mask_matching` masks the cells `find_all` reports and no others, where
/// the matches meet on a row (#670). The two share the matching engine, so
/// they agreed before too — on cells no match should have taken.
#[test]
fn mask_matching_masks_exactly_the_cells_find_all_reports() -> termlens::Result<()> {
    // Five rows of `a`: two matches, rows 0–1 and 2–3, and row 4 in none.
    let s = Screen::parse("size: 3x5  cursor: 0,0\na\na\na\na\na")?;
    assert_eq!(s.mask_matching("a\na", '#').text(), "#\n#\n#\n#\na");
    assert_eq!(s.find_all("a\na"), [(0, 0), (2, 0)]);
    // The wide rows: one match, rows 0–1, so row 2 keeps its text; a masked
    // wide character is two fill cells.
    let s = Screen::parse("size: 4x3  cursor: 0,0\na東\n東東\n東東")?;
    assert_eq!(s.mask_matching("東\n東東", '#').text(), "a##\n####\n東東");
    assert_eq!(s.find_all("東\n東東"), [(0, 1)]);
    Ok(())
}

#[test]
fn mask_rect_blanks_the_rectangle_and_keeps_everything_else() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[1mmyapp\e[0m         12:34:56\nrow two\nDONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let masked = s.mask_rect(14.., ..1);
    assert_eq!(masked.row_text(0).trim_end(), "myapp", "{masked}");
    assert_eq!(
        masked.row_text(1).trim_end(),
        "row two",
        "the other rows are untouched: {masked}"
    );
    assert_eq!(masked.size(), s.size());
    assert_eq!(masked.cursor(), s.cursor());
    assert!(
        masked.cell(0, 0).unwrap().style().bold,
        "styles survive: {}",
        masked.with_styles()
    );
    assert_eq!(masked.title(), s.title(), "out-of-band state is shared");
    assert!(s.contains("12:34:56"), "the original is not mutated");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The point of a grid-aware mask: the width never changes.
#[test]
fn mask_matching_keeps_the_width_and_masks_both_columns_of_a_wide_character() -> termlens::Result<()>
{
    let mut t = emit(&["--raw", r"at 12:34:56 in 汉字 town\nDONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let masked = s.mask_matching("12:34:56", '▒');
    assert_eq!(
        masked.row_text(0).trim_end(),
        "at ▒▒▒▒▒▒▒▒ in 汉字 town",
        "{masked}"
    );
    assert_eq!(
        masked.row_text(0).chars().count(),
        s.row_text(0).chars().count(),
        "same width"
    );
    assert_eq!(
        masked.find("in"),
        s.find("in"),
        "nothing after the field moved"
    );

    let wide = s.mask_matching("汉", '#');
    assert_eq!(
        wide.row_text(0).trim_end(),
        "at 12:34:56 in ##字 town",
        "{wide}"
    );
    assert!(
        !wide.cell(0, 15).unwrap().is_wide(),
        "two narrow fill cells now"
    );
    assert_eq!(wide.find("town"), s.find("town"), "the tail did not move");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `rect_text` was the only region reader with no test (#455): every sibling
/// that takes the same range arguments has one above, and this is the one a
/// test author reaches for first — one pane of a split layout. Its rustdoc
/// makes four promises, and each is asserted here.
///
/// Row 1 is `ab中cd  `: `a` `b`, the wide `中` across columns 2–3, `c` `d`,
/// and trailing blanks — the row that carries both the wide-character rule
/// and the whitespace one.
#[test]
fn rect_text_reads_a_rectangle_clamps_and_keeps_a_cut_wide_character() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"left | right\nab中cd  \nrow three\nDONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();

    // Inside the grid: exactly its columns, exactly its rows.
    assert_eq!(s.rect_text(0..4, 0..1), "left");
    assert_eq!(s.rect_text(7..12, 0..1), "right");
    assert_eq!(s.rect_text(0..3, 2..4), "row\nDON");

    // Out-of-range bounds clamp rather than panic, on both axes: asking for
    // more screen than exists is allowed, and means the screen that exists.
    assert_eq!(s.rect_text(7..999, 0..1), s.rect_text(7.., 0..1));
    assert_eq!(s.rect_text(0..4, 0..999), s.rect_text(0..4, ..));
    assert_eq!(
        s.rect_text(999..1000, ..),
        "\n\n\n\n\n",
        "past the right edge: six empty rows"
    );

    // Trailing whitespace is stripped per row, as `Screen::text` does.
    assert_eq!(s.rect_text(4.., 1..2), "cd", "the row's trailing blanks go");
    assert_eq!(
        s.rect_text(0..3, 0..1),
        "lef",
        "no trailing space was invented"
    );

    // A wide character contributes where its *leading* cell sits, even when
    // the rectangle cuts it in half — and its continuation cell contributes
    // nothing at all, not even a space. The case a refactor breaks quietly.
    assert_eq!(
        s.rect_text(2..3, 1..2),
        "中",
        "leading cell alone: the whole glyph"
    );
    assert_eq!(s.rect_text(3..6, 1..2), "cd", "continuation alone: nothing");
    assert_eq!(
        s.rect_text(0..6, 1..2),
        "ab中cd",
        "both halves: once, not twice"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A backwards range is a mistake in the calling source, not a fact about
/// the terminal, so it panics the way `&slice[3..0]` does — and the message
/// names the axis and quotes the caller's own numbers, taken *before*
/// clamping, so a swapped `(cols, rows)` is recognisable from it (#455).
///
/// The bounds are computed rather than written out: clippy's
/// `reversed_empty_ranges` already refuses a literal `5..2`, which is the
/// case the rustdoc says this panic exists to cover beyond it.
#[test]
#[should_panic(expected = "rect_text: column range starts at 5 but ends at 2")]
fn rect_text_panics_on_a_backwards_column_range() {
    let s = termlens::Screen::parse("size: 10x2  cursor: 0,0\nhello\n").expect("a saved screen");
    let (from, to) = std::hint::black_box((5u16, 2u16));
    let _ = s.rect_text(from..to, ..);
}

#[test]
#[should_panic(expected = "rect_text: row range starts at 5 but ends at 3")]
fn rect_text_panics_on_a_backwards_row_range() {
    let s = termlens::Screen::parse("size: 10x2  cursor: 0,0\nhello\n").expect("a saved screen");
    // Out of range *and* backwards, on a two-row screen. Clamped first,
    // `5..3` would become `2..2` — not inverted, so no panic, and an empty
    // string that reads as "this pane is empty". Checked first, as the
    // rustdoc promises, it panics and quotes the numbers that were written.
    let (from, to) = std::hint::black_box((5u16, 3u16));
    let _ = s.rect_text(.., from..to);
}

#[test]
fn mask_cells_blanks_by_predicate() -> termlens::Result<()> {
    let mut t = emit(&["--raw", r"keep \e[2mfaint\e[0m keep\nDONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let masked = s.mask_cells(|c| c.style().dim);
    assert_eq!(masked.row_text(0).trim_end(), "keep       keep", "{masked}");
    assert!(
        masked.with_styles().to_string().contains("0: 5-9 dim"),
        "the style run is kept so a dim field stays visibly a field:\n{}",
        masked.with_styles()
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[cfg(feature = "regex")]
mod patterns {
    use super::*;
    use regex::Regex;

    #[test]
    fn an_empty_match_at_the_end_of_a_row_is_one_past_its_last_cell() -> termlens::Result<()> {
        // Six columns: a full row, a short row, a full row ending in a wide
        // character. An empty match at a row's end is reported by one rule,
        // the column a character printed next would start at, and never as
        // the second column of a wide character (#853).
        let s = Screen::parse("size: 6x3  cursor: 0,0\nabcdef\nab\nabcd中")?;
        let end = Regex::new("$").unwrap();
        assert_eq!(
            s.find_all_matches(&end),
            [
                (0, 6, String::new()),
                (1, 2, String::new()),
                (2, 6, String::new())
            ],
            "{s}"
        );
        Ok(())
    }

    #[test]
    fn a_pattern_matches_within_a_row_and_reports_cell_columns() -> termlens::Result<()> {
        let mut t = emit(&["--raw", r"汉 myapp v1.42.0 ready\nbuild 7\nDONE", "--wait"])?;
        t.wait_until(|s| s.contains("DONE"))?;
        let s = t.screen();
        let version = Regex::new(r"v\d+\.\d+\.\d+").unwrap();
        assert_eq!(
            s.find_match(&version),
            Some((0, 9, "v1.42.0".to_owned())),
            "the column is a cell column, after the two-column 汉: {s}"
        );
        assert!(s.matches(&version));
        let digits = Regex::new(r"\d+").unwrap();
        assert_eq!(
            s.find_all_matches(&digits),
            [
                (0, 10, "1".to_owned()),
                (0, 12, "42".to_owned()),
                (0, 15, "0".to_owned()),
                (1, 6, "7".to_owned()),
            ],
            "{s}"
        );
        // A pattern never spans rows.
        assert!(!s.matches(&Regex::new(r"ready\nbuild").unwrap()));
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
        Ok(())
    }

    #[test]
    fn wait_until_matches_returns_the_screen_it_matched() -> termlens::Result<()> {
        let mut t = emit(&["counting: ", "--sleep", "200ms", "42", "--wait"])?;
        // `\d+$` would already hold once the `4` lands; the wait targets
        // the last thing painted (#502).
        let prompt = Regex::new(r"counting: 42$").unwrap();
        let matched = t.wait_until_matches(&prompt)?;
        assert!(matched.matches(&prompt), "{matched}");
        assert_eq!(matched.find_match(&prompt).unwrap().2, "counting: 42");
        // And a pattern that never appears is the ordinary timeout.
        let never = Regex::new(r"never \d+").unwrap();
        let err = t
            .wait_until_matches_for(&never, Duration::from_millis(200))
            .unwrap_err();
        assert!(matches!(err, termlens::Error::Timeout { .. }), "{err}");
        // The timeout names the pattern, which a closure's cannot (#840).
        assert!(
            err.to_string()
                .lines()
                .next()
                .is_some_and(|line| line.contains(r"a row matching `never \d+`")),
            "{err}"
        );
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
        Ok(())
    }

    /// A pattern is folded to NFC, as a needle is, so `regex::escape` of
    /// decomposed text (the form macOS keeps file names in) matches the
    /// same text on screen (#847). Only the row was folded, so `contains`
    /// found it while `matches` did not, a wait on it timed out, and
    /// `mask_matches` left the text it was given to redact.
    #[test]
    fn a_pattern_in_nfd_matches_what_a_needle_in_nfd_finds() -> termlens::Result<()> {
        let mut t = emit(&["cafe\u{301} ok", "--wait"])?;
        t.wait_until(|s| s.contains("ok"))?;
        let s = t.screen();
        let name = "cafe\u{301}";
        let re = Regex::new(&regex::escape(name)).unwrap();
        assert_eq!(s.find(name), Some((0, 0)), "{s}");
        assert!(s.matches(&re), "{s}");
        assert_eq!(s.find_match(&re), Some((0, 0, "caf\u{e9}".to_owned())));
        assert_eq!(
            s.mask_matches(&re, '#').row_text(0),
            s.mask_matching(name, '#').row_text(0)
        );
        assert_eq!(s.mask_matches(&re, '#').row_text(0).trim_end(), "#### ok");
        t.wait_until_matches_for(&re, Duration::from_millis(500))?;
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
        Ok(())
    }

    /// A volatile field — this process's id — masked by shape, then
    /// snapshotted: the snapshot is stable across runs because the mask
    /// keeps the width whatever the number was.
    #[test]
    fn a_masked_volatile_field_snapshots_stably() -> termlens::Result<()> {
        let mut t = emit(&["pid ", "--pid", " running\nDONE", "--wait"])?;
        t.wait_until(|s| s.contains("DONE"))?;
        let s = t.screen();
        let digits = Regex::new(r"\d+").unwrap();
        let masked = s.mask_matches(&digits, '#');
        assert!(
            masked.find("running").is_some(),
            "the word after the field is still there: {masked}"
        );
        // The width follows the pid, so the stable assertion is about
        // shape, not about the exact string.
        let row = masked.row_text(0);
        let field: String = row.chars().filter(|&c| c == '#').collect();
        assert!(!field.is_empty(), "{masked}");
        assert!(row.trim_end().starts_with("pid #"), "{masked}");
        assert!(row.trim_end().ends_with("# running"), "{masked}");
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
        Ok(())
    }
}

/// `mask_matching` is documented as matching "the way `find_all` matches",
/// and `find_all` spans rows. The mask ran its matcher one row at a time, so
/// a needle crossing a row boundary was reported and then left on screen —
/// the one failure mode a mask exists to prevent (#300).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY re-renders the grid, so the wide-character columns this asserts on are its own (#149)"
)]
fn a_mask_covers_a_needle_that_spans_rows() -> termlens::Result<()> {
    // Two occurrences, one of them crossing a wide character, and a row that
    // must survive untouched between them.
    // Two writes with a pause between them, the way a read boundary once
    // split the one write this used to be: the 0.11.3 release stress run
    // (ubuntu, 4 threads) snapshotted after `KEEP ME` with row 4 still
    // unpainted, and the needle spanning rows 3–4 had nothing to match.
    let mut t = emit(&[
        "--raw",
        r"abc\r\ndef\r\nKEEP ME\r\nab東\r\n",
        "--sleep",
        "300ms",
        "--raw",
        r"def\r\n",
        "--wait",
    ])?;
    // `KEEP ME` is the third line, not the last: the last thing painted is
    // the final `\r\n`, which parks the cursor on row 5 (DESIGN §2).
    t.wait_until(|s| s.cursor().0 == 5)?;
    let screen = t.screen();

    assert_eq!(screen.find_all("abc\ndef"), vec![(0, 0)]);
    let masked = screen.mask_matching("abc\ndef", '*');
    assert!(
        masked.find_all("abc\ndef").is_empty(),
        "the needle survived the mask:\n{masked}"
    );
    assert_eq!(masked.row_text(0).trim_end(), "***");
    assert_eq!(masked.row_text(1).trim_end(), "***");
    // Everything outside the match is untouched, styles included.
    assert_eq!(masked.row_text(2).trim_end(), "KEEP ME");
    assert_eq!(masked.row_text(3).trim_end(), "ab東");
    assert_eq!(masked.size(), screen.size());
    assert_eq!(masked.cursor(), screen.cursor());

    // A wide character under the match becomes two fill cells, so the row
    // keeps its width — the invariant every mask holds.
    let wide = screen.mask_matching("ab東\ndef", '#');
    assert_eq!(wide.row_text(3).trim_end(), "####");
    assert_eq!(wide.row_text(4).trim_end(), "###");
    assert_eq!(wide.row_text(2).trim_end(), "KEEP ME");
    assert!(wide.find_all("ab東\ndef").is_empty(), "{wide}");

    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

/// Which `beta` is the selected one (#787). A list draws its selected row
/// reversed across its width, and a pane repeats the selection's name in
/// cyan: `find_all` finds both, and `find_by` names one cell and no text.
#[test]
fn a_highlighted_row_is_found_by_its_style() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"  alpha\n\e[7m> beta    \e[0m  \e[36mbeta\e[0m\n  gamma\nDONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let styled = s.with_styles();
    assert_eq!(s.find_all("beta"), [(1, 2), (1, 12)], "{styled}");
    assert_eq!(
        s.find_all_styled("beta", |c| c.style().reverse),
        [(1, 2)],
        "{styled}"
    );
    let cyan = |c: &termlens::Cell| c.style().fg == Color::Indexed(6);
    assert_eq!(s.find_all_styled("beta", cyan), [(1, 12)], "{styled}");

    // The selected row: one run, the highlight's full width, its text
    // without the highlighted padding.
    let selected = s.runs_where(|c| c.style().reverse);
    let runs: Vec<_> = selected
        .iter()
        .map(|run| (run.row, run.cols.clone(), run.text.as_str()))
        .collect();
    assert_eq!(runs, [(1, 0..10, "> beta")], "{styled}");
    let pane: Vec<_> = s
        .runs_where(cyan)
        .into_iter()
        .map(|run| (run.row, run.cols, run.text))
        .collect();
    assert_eq!(pane, [(1, 12..16, "beta".to_owned())], "{styled}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A needle whose cells do not all pass is no match, wherever the style
/// changes inside it; one whose cells pass under two styles is. And only
/// matches use up cells: a plain occurrence overlapping a styled one does
/// not hide it, as it would if the styled search filtered `find_all`.
#[test]
fn a_needle_that_spans_a_style_change() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[1mbe\e[0mta\n\e[31mre\e[32md\e[0m\na\e[7maa\e[0m\nDONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let styled = s.with_styles();
    let bold = |c: &termlens::Cell| c.style().bold;
    assert_eq!(s.find_all("beta"), [(0, 0)], "{styled}");
    assert!(
        s.find_all_styled("beta", bold).is_empty(),
        "half bold: {styled}"
    );
    assert_eq!(s.find_all_styled("be", bold), [(0, 0)], "{styled}");

    // Red then green: both coloured, so the whole word is; red alone is not.
    let coloured = |c: &termlens::Cell| c.style().fg != Color::Default;
    assert_eq!(s.find_all_styled("red", coloured), [(1, 0)], "{styled}");
    let red = |c: &termlens::Cell| c.style().fg == Color::Indexed(1);
    assert!(s.find_all_styled("red", red).is_empty(), "{styled}");
    let runs: Vec<_> = s
        .runs_where(coloured)
        .into_iter()
        .map(|run| (run.row, run.cols, run.text))
        .collect();
    assert_eq!(
        runs,
        [(1, 0..3, "red".to_owned())],
        "one run across the change: {styled}"
    );

    // `a` plain, then `aa` reversed. `find_all` takes the first two and
    // leaves one; the styled search refuses that first pair and finds the
    // reversed one it overlaps.
    assert_eq!(s.find_all("aa"), [(2, 0)], "{styled}");
    assert_eq!(
        s.find_all_styled("aa", |c| c.style().reverse),
        [(2, 1)],
        "{styled}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A wide character covers two columns in a styled search as in `find_all`:
/// the column reported after one is the real one, and a run takes the
/// character whole, judged by the cell that holds it. Its second cell is
/// empty, so a predicate on the contents would split every wide character
/// if it were asked about that cell.
#[test]
fn a_styled_search_keeps_wide_characters_whole() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[7m東京\e[0m東京\n\e[7m東\e[0mab\e[7mab\e[0m\nDONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let styled = s.with_styles();
    let reverse = |c: &termlens::Cell| c.style().reverse;
    assert_eq!(s.find_all("東京"), [(0, 0), (0, 4)], "{styled}");
    assert_eq!(s.find_all_styled("東京", reverse), [(0, 0)], "{styled}");
    assert_eq!(s.find_all_styled("ab", reverse), [(1, 4)], "{styled}");

    let runs =
        |pred: &dyn Fn(&termlens::Cell) -> bool| -> Vec<(u16, std::ops::Range<u16>, String)> {
            s.runs_where(pred)
                .into_iter()
                .map(|run| (run.row, run.cols, run.text))
                .collect()
        };
    assert_eq!(
        runs(&reverse),
        [
            (0, 0..4, "東京".to_owned()),
            (1, 0..2, "東".to_owned()),
            (1, 4..6, "ab".to_owned()),
        ],
        "{styled}"
    );
    assert_eq!(
        runs(&|c| !c.contents().is_empty()),
        [
            (0, 0..8, "東京東京".to_owned()),
            (1, 0..6, "東abab".to_owned()),
            (2, 0..4, "DONE".to_owned()),
        ],
        "{styled}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A multi-row needle is matched as `find_all` matches it, every cell it
/// covers asked: the end of its first row, the whole rows between, the
/// start of its last. A candidate refused spends nothing, so on four rows
/// of `a`, the first plain, a three-row needle is found on rows 1 to 3,
/// where `find_all`'s one match takes rows 0 to 2.
#[test]
fn a_styled_search_spans_rows_as_find_all_does() -> termlens::Result<()> {
    let reverse = |c: &termlens::Cell| c.style().reverse;
    let s = Screen::parse(
        "size: 3x4  cursor: 0,0\na\na\na\na\n\nstyles:\n1: 0 reverse\n2: 0 reverse\n3: 0 reverse",
    )?;
    assert_eq!(s.find_all("a\na\na"), [(0, 0)]);
    assert_eq!(s.find_all_styled("a\na\na", reverse), [(1, 0)]);

    // `xb`, `cd`, `ey`: the needle `b\ncd\ne` covers the `b`, all of `cd`
    // and the `e`, and not the `x` or the `y`.
    let screen = |styles: &str| {
        Screen::parse(&format!(
            "size: 3x3  cursor: 0,0\nxb\ncd\ney\n\nstyles:\n{styles}"
        ))
    };
    let all = screen("0: 1 reverse\n1: 0-1 reverse\n2: 0 reverse")?;
    assert_eq!(all.find_all_styled("b\ncd\ne", reverse), [(0, 1)]);
    let middle_half = screen("0: 1 reverse\n1: 0 reverse\n2: 0 reverse")?;
    assert!(middle_half.find_all_styled("b\ncd\ne", reverse).is_empty());
    let last_plain = screen("0: 1 reverse\n1: 0-1 reverse")?;
    assert!(last_plain.find_all_styled("b\ncd\ne", reverse).is_empty());
    Ok(())
}

/// The fastest of `runs` timings of `search`: a transient stall on a loaded
/// machine has to hit every run to count.
fn fastest<T>(runs: usize, search: impl Fn() -> T) -> Duration {
    (0..runs)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(search());
            start.elapsed()
        })
        .min()
        .expect("at least one run")
}

/// Every search costs a small multiple of the work it cannot avoid. Each
/// used to re-read the whole grid for every row it visited, asking whether
/// the screen was ASCII, so `find` on 1000x1000 took three seconds where
/// `contains` took six milliseconds — and `contains` too, once the first
/// non-ASCII cell came late (#584).
///
/// Timed against a reference on the same screen rather than against a
/// clock, so a slow or loaded machine slows both sides: one pass over the
/// grid (`contains` on an ASCII screen) for a search, and building the
/// masked screen (a mask that matches nothing) for a mask, which clones
/// every cell. The rows are what multiplied the cost, so the screen is as
/// tall as a terminal may be.
#[test]
fn every_search_costs_a_small_multiple_of_the_work_it_cannot_avoid() {
    const COLS: usize = 200;
    const ROWS: usize = 1000;
    const BOUND: u32 = 10;
    // Each row a run of the alphabet, so `zzz` is nowhere and every search
    // reads the whole grid before it gives up.
    let grid = |last: Option<char>| {
        let mut text = format!("size: {COLS}x{ROWS}  cursor: 0,0\n");
        for row in 0..ROWS {
            let mut line: String = (0..COLS)
                .map(|col| char::from(b'a' + ((row + col) % 26) as u8))
                .collect();
            if let (true, Some(ch)) = (row + 1 == ROWS, last) {
                line.pop();
                line.push(ch);
            }
            text.push_str(&line);
            text.push('\n');
        }
        Screen::parse(&text).expect("the grid is well formed")
    };
    let ascii = grid(None);
    let late = grid(Some('\u{e9}'));
    assert!(ascii.find("zzz").is_none() && !late.contains("zzz"));

    let pass = || {
        std::hint::black_box(ascii.contains("zzz"));
    };
    let build = || {
        std::hint::black_box(ascii.mask_cells(|_| false));
    };
    // A search and its reference are timed side by side, and the pair is
    // timed again, up to three times, before the bound is called broken. A
    // scheduler that parks the search on a loaded runner can stretch two
    // runs of one side and none of the other (a Windows stress shard at 16
    // threads saw `find_all` at 10.2 times), while the regression this test
    // exists for (#584) was hundreds of times, every time.
    let within = |name: &str, search: &dyn Fn(), reference: &dyn Fn()| {
        let mut worst = (Duration::ZERO, Duration::ZERO);
        for _ in 0..3 {
            let base = fastest(3, reference);
            let took = fastest(3, search);
            if took < base * BOUND {
                return;
            }
            worst = (took, base);
        }
        let (took, base) = worst;
        panic!(
            "{name} took {took:?}, {:.0} times its reference ({base:?}), three times over",
            took.as_secs_f64() / base.as_secs_f64()
        );
    };
    within(
        "find",
        &|| {
            std::hint::black_box(ascii.find("zzz"));
        },
        &pass,
    );
    within(
        "find_all",
        &|| {
            std::hint::black_box(ascii.find_all("zzz"));
        },
        &pass,
    );
    within(
        "find across rows",
        &|| {
            std::hint::black_box(ascii.find("a\nzzz"));
        },
        &pass,
    );
    within(
        "locate",
        &|| {
            std::hint::black_box(ascii.locate("zzz"));
        },
        &pass,
    );
    within(
        "contains, a non-ASCII needle",
        &|| {
            std::hint::black_box(ascii.contains("z\u{e9}"));
        },
        &pass,
    );
    within(
        "contains, the last cell non-ASCII",
        &|| {
            std::hint::black_box(late.contains("zzz"));
        },
        &pass,
    );
    within(
        "find, the last cell non-ASCII",
        &|| {
            std::hint::black_box(late.find("zzz"));
        },
        &pass,
    );
    within(
        "find_all_styled",
        &|| {
            std::hint::black_box(ascii.find_all_styled("zzz", |c| c.style().bold));
        },
        &pass,
    );
    within(
        "mask_matching",
        &|| {
            std::hint::black_box(ascii.mask_matching("zzz", '#'));
        },
        &build,
    );
    #[cfg(feature = "regex")]
    {
        let re = regex::Regex::new("zzz").unwrap();
        within(
            "matches",
            &|| {
                std::hint::black_box(ascii.matches(&re));
            },
            &pass,
        );
        within(
            "find_match",
            &|| {
                std::hint::black_box(ascii.find_match(&re));
            },
            &pass,
        );
        within(
            "find_all_matches",
            &|| {
                std::hint::black_box(ascii.find_all_matches(&re));
            },
            &pass,
        );
        within(
            "mask_matches",
            &|| {
                std::hint::black_box(ascii.mask_matches(&re, '#'));
            },
            &build,
        );
    }
}

/// STABILITY.md names the methods whose `regex::Regex` parameter follows
/// `regex`'s major version, "and nothing else is delegated", so a public
/// method taking one that the list leaves out falls under termlens's own
/// promise by the letter. `wait_until_matches_for` was left out. Every
/// public function in the library's source whose signature names
/// `regex::Regex` has to be in the list.
#[test]
fn stability_names_every_method_that_takes_a_regex() {
    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("the source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let stability =
        std::fs::read_to_string(root.join("../../docs/STABILITY.md")).expect("docs/STABILITY.md");
    let start = stability
        .find("the `regex::Regex` parameter type of")
        .expect("STABILITY.md names the regex boundary");
    let listed = &stability[start..][..stability[start..].find("follows").unwrap()];
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    let mut found = Vec::new();
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        for (at, _) in source.match_indices("pub fn ") {
            let rest = &source[at + "pub fn ".len()..];
            let signature = &rest[..rest.find('{').unwrap_or(rest.len())];
            if !signature.contains("regex::Regex") {
                continue;
            }
            let name = &signature[..signature.find(['(', '<']).unwrap()];
            found.push(name.to_owned());
            assert!(
                listed.contains(&format!("`{name}`")),
                "{name} in {} takes a regex::Regex, and STABILITY.md does not name it:\n{listed}",
                file.display()
            );
        }
    }
    assert!(found.len() >= 6, "found only {found:?}");
}
