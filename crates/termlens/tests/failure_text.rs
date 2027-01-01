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

/// The same for a `Screen` printed with `{:?}`, as `dbg!` and
/// `assert_eq!` print it.
#[test]
fn the_debug_form_of_a_screen_has_lines_that_can_be_copied() -> termlens::Result<()> {
    let text = format!("size: 35x2  cursor: 0,22\n{}\n{}", ROWS[0], ROWS[1]);
    let screen = Screen::parse(&text)?;
    assert_eq!(format!("{screen:?}"), format!("Screen(\n{text}\n)"));
    Ok(())
}
