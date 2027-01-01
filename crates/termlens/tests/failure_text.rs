//! What a failed test prints. The text of an error is checked elsewhere;
//! here the output of tests that really fail is read, the way somebody
//! reads it in a CI log.

use std::time::Duration;

use termlens::{Key, Screen, Terminal};

mod common;

/// Which test fails, in the run of this binary that is meant to.
const FAILS: &str = "TERMLENS_TEST_FAILS";

/// Its last row is full, as a status bar's is: one character more on that
/// line, and the text is no screen any more (#1001).
const ROWS: [&str; 2] = [
    "What is your name? Ada",
    "Ready ------------------- 12:30 UTC",
];

fn wait_in_vain(fails: &str) -> termlens::Result<Option<termlens::Screen>> {
    if std::env::var(FAILS).as_deref() != Ok(fails) {
        return Ok(None);
    }
    let mut t = common::spawn_emit(
        Terminal::builder().size(35, 2),
        &[
            "--raw",
            &format!(r"{}\r\n{}\e[1;23H", ROWS[0], ROWS[1]),
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("12:30 UTC") && s.cursor() == (0, 22, true))?;
    let waited = t.wait_until_for(|s| s.contains("never"), Duration::from_millis(200));
    t.send(Key::Enter)?;
    waited.map(Some)
}

/// Passes in an ordinary run, where it does nothing.
#[test]
fn fails_through_the_question_mark() -> termlens::Result<()> {
    wait_in_vain("question mark")?;
    Ok(())
}

/// Passes in an ordinary run, where it does nothing.
#[test]
fn fails_through_unwrap() {
    wait_in_vain("unwrap").unwrap();
}

/// Everything that the failing test `name` of this binary prints.
fn output_of(name: &str, fails: &str) -> termlens::Result<String> {
    let out = common::rerun_self(&["emit"])?
        .args(["--exact", name])
        .env(FAILS, fails)
        .env_remove("RUST_BACKTRACE")
        .output()?;
    assert!(!out.status.success(), "the test is meant to fail");
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn a_failed_test_prints_the_message_and_a_screen_that_can_be_copied() -> termlens::Result<()> {
    for (name, fails, before) in [
        (
            "fails_through_the_question_mark",
            "question mark",
            "Error: ",
        ),
        (
            "fails_through_unwrap",
            "unwrap",
            "called `Result::unwrap()` on an `Err` value: ",
        ),
    ] {
        let output = output_of(name, fails)?;
        let message = format!(
            "{before}timed out after 200ms: the condition of `wait_until` never became true ("
        );
        let (_, rest) = output
            .split_once(&message)
            .unwrap_or_else(|| panic!("{message}\nis not in\n{output}"));
        let (place, screen) = rest
            .split_once(")\n--- screen at timeout ---\nsize: 35x2  cursor: 0,22\n")
            .unwrap_or_else(|| panic!("no screen in\n{output}"));
        assert!(place.contains("failure_text.rs:"), "{output}");
        assert!(!output.contains("Timeout {"), "{output}");

        // The lines from `size:` to the last row are a saved screen as they
        // stand in the log.
        let rows: Vec<&str> = screen.lines().take(ROWS.len()).collect();
        assert_eq!(rows, ROWS, "{output}");
        let copied = format!("size: 35x2  cursor: 0,22\n{}\n", rows.join("\n"));
        assert_eq!(Screen::parse(&copied)?.text().trim_end(), ROWS.join("\n"));
    }
    Ok(())
}

/// The row that is selected can be all that a test waited for. So the message
/// has the colours and styles too, in the lines that a saved screen has for
/// them, and the whole can be read back.
#[test]
fn a_failed_wait_shows_the_colours_and_styles() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().size(12, 4),
        &[
            "--raw",
            r"\e[1mFruit\e[m\r\n\e[7mApples\e[m\r\nPears",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("Pears"))?;
    let soon = Duration::from_millis(100);
    let on_pears = |s: &Screen| !s.find_all_styled("Pears", |c| c.style().reverse).is_empty();
    let message = t.wait_until_for(on_pears, soon).unwrap_err().to_string();
    let (_, below) = message.split_once('\n').expect("the screen");
    assert_eq!(
        below,
        "--- screen at timeout ---\nsize: 12x4  cursor: 2,5\nFruit\nApples\nPears\n\n\n\
         styles:\n0: 0-4 bold\n1: 0-5 reverse"
    );

    let (_, copied) = below.split_once('\n').expect("the screen");
    let read_back = Screen::parse(copied)?;
    let shown = t.screen();
    assert_eq!(
        read_back.with_styles().to_string(),
        shown.with_styles().to_string()
    );

    // Every kind of error that shows a screen does.
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    let ended = t.wait_until(on_pears).unwrap_err().to_string();
    let closed = t.send(Key::Enter).unwrap_err().to_string();
    for message in [ended, closed] {
        assert!(message.ends_with("\n1: 0-5 reverse"), "{message}");
    }
    Ok(())
}

/// A picture in many colours has so many of them that the list would bury
/// the text. The line above the screen says that they are left out.
#[test]
fn a_picture_in_many_colours_is_shown_without_them() -> termlens::Result<()> {
    // Each second cell of 20 rows has a colour: 25 in a row.
    let rows = vec!["x".repeat(50); 20].join("\n");
    let coloured = |last: &str| {
        let row: Vec<_> = (0..25).map(|col| format!("{} fg=1", col * 2)).collect();
        let list: Vec<_> = (0..20)
            .map(|n| format!("{n}: {}", row.join("; ")))
            .collect();
        format!(
            "size: 50x20  cursor: 0,0\n{rows}\n\nstyles:\n{}{last}",
            list.join("\n")
        )
    };
    let listed = coloured("");
    let printed = format!("{:?}", Screen::parse(&listed)?);
    assert_eq!(printed, format!("Screen(\n{listed}\n)"));

    let one_more = Screen::parse(&coloured("; 49 fg=2"))?;
    assert_eq!(
        format!("{one_more:?}"),
        format!(
            "Screen(without its 501 stretches of colours and styles\n\
             size: 50x20  cursor: 0,0\n{rows}\n)"
        )
    );

    let cells = (0..600).map(|n| format!(r"\e[38;5;{}mx", n % 200 + 16));
    let picture = cells.collect::<String>() + "ready";
    let mut t = common::spawn_emit(
        Terminal::builder().size(40, 20),
        &["--raw", &picture, "--wait"],
    )?;
    t.wait_until(|s| s.contains("ready"))?;
    let soon = Duration::from_millis(100);
    let message = t.wait_until_for(|_| false, soon).unwrap_err().to_string();
    let (_, below) = message.split_once('\n').expect("the screen");
    assert_eq!(
        below,
        format!(
            "--- screen at timeout, without its 601 stretches of colours and styles ---\n{}",
            t.screen()
        )
    );
    Ok(())
}

/// Two screens that differ in the selected row alone: `assert_eq!` printed the
/// same text for both.
#[test]
fn the_debug_form_of_a_screen_shows_which_row_is_selected() -> termlens::Result<()> {
    let text = "size: 6x2  cursor: hidden\nApples\nPears\n\nstyles:\n";
    let [first, second] = [0, 1].map(|row| Screen::parse(&format!("{text}{row}: 0-5 reverse")));
    let (first, second) = (first?, second?);
    assert_ne!(first, second);
    assert_eq!(
        format!("{first:?}"),
        format!("Screen(\n{text}0: 0-5 reverse\n)")
    );
    assert_ne!(format!("{first:?}"), format!("{second:?}"));
    Ok(())
}

/// A plain `Screen` printed with `{:?}`, as `dbg!` and `assert_eq!` print it.
#[test]
fn the_debug_form_of_a_screen_has_lines_that_can_be_copied() -> termlens::Result<()> {
    let text = format!("size: 35x2  cursor: 0,22\n{}\n{}", ROWS[0], ROWS[1]);
    let screen = Screen::parse(&text)?;
    assert_eq!(format!("{screen:?}"), format!("Screen(\n{text}\n)"));
    Ok(())
}
