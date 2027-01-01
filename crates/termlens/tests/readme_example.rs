use std::time::Duration;

use termlens::{Error, Key, Terminal};

mod common;
use common as util;

/// The line that the README's Quick start ends in, against a full-screen
/// program. The Quick start itself is followed, word for word, by
/// `.github/scripts/check-quick-start.sh`.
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

/// The README's recipe for a screen that never stands still, with its own
/// lines, against a clock that moves all the time (#1020). The clock goes on
/// once its question behind a picture is answered, so termlens has each one in
/// turn. A sleep of a millisecond takes more than 100 on a busy macOS machine,
/// and there every picture did come to rest. Windows' own console answers by
/// itself and draws at most once in 8 ms, so there each stays for a while.
#[test]
fn the_readmes_way_with_a_moving_screen_masks_the_clock() -> termlens::Result<()> {
    let mut steps = vec!["--raw-mode", "q quits", "--loop"];
    for clock in ["tick 00001", "tick 00002"] {
        steps.extend(["--csi", "2;1H", clock]);
        steps.extend(if cfg!(all(windows, not(newer_conpty))) {
            ["--sleep", "30ms"].as_slice()
        } else {
            // The answer is `ESC [ 2 ; 11 R`.
            ["--csi", "6n", "--skip", "7"].as_slice()
        });
    }
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(40, 5)
            .timeout(Duration::from_secs(30)),
        &steps,
    )?;

    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md"))?;
    for line in [
        r#"let screen = t.wait_until(|s| s.contains("tick ") && s.contains("q quits"))?;"#,
        "let screen = screen.mask_rect(col + 5..col + 11, row..row + 1);",
    ] {
        assert!(readme.contains(line), "the README no longer has {line}");
    }

    let screen = t.wait_until(|s| s.contains("tick ") && s.contains("q quits"))?;
    let (row, col) = screen.find("tick ").expect("the clock");
    let screen = screen.mask_rect(col + 5..col + 11, row..row + 1);
    assert_eq!(screen.row_text(row).trim_end(), "tick", "{screen}");
    assert_eq!(screen.row_text(0).trim_end(), "q quits", "{screen}");

    // Why the recipe is needed: this screen never rests. A busy machine that
    // runs the program late can leave one picture there for 100 ms, so of a
    // few tries one must time out.
    let mut times_out = || {
        let settled = t.snapshot_after_for(|s| s.contains("tick "), Duration::from_secs(1));
        matches!(settled, Err(Error::Timeout { .. }))
    };
    assert!((0..5).any(|_| times_out()), "it came to rest on every try");
    Ok(())
}

/// The README's picture of a short moment: the wait returns it, and the
/// program moves on behind it (#1020, #982).
#[test]
fn the_readmes_way_to_picture_a_moment_keeps_that_screen() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(40, 5)
            .timeout(Duration::from_secs(30)),
        &[
            "Saving", "--wait", "--csi", "2J", "--csi", "H", "Saved", "--wait",
        ],
    )?;

    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md"))?;
    let line = r#"let saving = t.wait_until(|s| s.contains("Saving"))?;"#;
    assert!(readme.contains(line), "the README no longer has {line}");

    let saving = t.wait_until(|s| s.contains("Saving"))?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Saved"))?;
    assert!(
        saving.contains("Saving") && !saving.contains("Saved"),
        "{saving}"
    );
    Ok(())
}
