use std::time::Duration;

use termlens::{Key, Terminal};

mod common;
use common as util;

/// Keep the README's first example compile-checked against a real fixture.
/// The README uses `myapp`; this test uses the equivalent workspace fixture so
/// Cargo can build and run it in CI.
#[test]
fn readme_example_compiles_and_runs() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(80, 24)
        .env_clear()
        .timeout(Duration::from_secs(5))
        .spawn(util::fixture_bin("hello-tui"))?;

    // The README's most distinctive line: wait for the marker, settle,
    // snapshot with styles — the macro makes the three decisions rule 2 of
    // `docs/DESIGN.md` §2 used to ask the reader to make by hand. The macro
    // is behind the default `insta` feature, so the no-default-features leg
    // takes the low-level spelling with the same three steps.
    #[cfg(feature = "insta")]
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("status: ready"));
    #[cfg(not(feature = "insta"))]
    insta::assert_snapshot!(t
        .snapshot_after(|s| s.contains("status: ready"))?
        .with_styles());

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The README's two ways to test a resize, with its own lines, against a
/// program that draws its size first and the rest of the screen one round
/// trip later (#1013). `resize_and_wait` with the size alone returned the
/// screen without that rest.
#[cfg(unix)]
#[test]
fn the_readmes_ways_to_test_a_resize_see_the_whole_new_screen() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(40, 5)
        .timeout(Duration::from_secs(30))
        .args(["--on-resize", "in-two-parts"])
        .spawn(util::fixture_bin("resize-echo"))?;
    t.wait_until(|s| s.contains("40x5") && s.contains("press q to quit"))?;

    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md"))?;
    let readme = readme.replace("\\|", "|");
    for line in [
        "t.resize(60, 14)?;",
        r#"termlens::assert_screen_snapshot!(t, after = |s| s.contains("60x14"));"#,
        r#"t.resize_and_wait(60, 14, |s| s.contains("60x14") && s.contains("q quits"))?;"#,
    ] {
        assert!(readme.contains(line), "the README no longer has {line}");
    }

    // For a snapshot of the whole screen.
    t.resize(60, 14)?;
    #[cfg(feature = "insta")]
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("60x14"), @r"
    size: 60x14  cursor: hidden
    size: 60x14
    q quits













    styles:
    (none)
    ");
    #[cfg(not(feature = "insta"))]
    assert!(t
        .snapshot_after(|s| s.contains("60x14"))?
        .contains("q quits"));

    // For one fact: the predicate names the text drawn last.
    t.resize_and_wait(40, 5, |s| s.contains("40x5") && s.contains("q quits"))?;
    let screen = t.resize_and_wait(60, 14, |s| s.contains("60x14") && s.contains("q quits"))?;
    assert_eq!(screen.row_text(1).trim_end(), "q quits", "{screen}");
    Ok(())
}
