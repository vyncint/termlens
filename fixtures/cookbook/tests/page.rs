//! Holds `docs/COOKBOOK.md` to this package. Its tests are the files in
//! `tests/recipes/`, word for word, so what a reader copies is what CI runs.
//! Its screens are what `myapp` draws. And what it says goes wrong does go
//! wrong, where `myapp` can show it. The two screens of `myapp` in
//! `docs/WHEN-A-TEST-FAILS.md` are held to it here as well.

use std::time::Duration;

use termlens::{Key, MouseMode, Screen, Terminal};

#[path = "../../../crates/termlens/tests/common/page.rs"]
mod page;

const PAGE: &str = "docs/COOKBOOK.md";

/// The headings of the page, in their order, and the file that each shows.
const RECIPES: [(&str, &str); 10] = [
    ("## 1. A command that prints something and ends", "prints"),
    ("## 2. What a key changes", "keys"),
    ("## 3. A form: type, correct, send off", "form"),
    ("## 4. A password", "password"),
    ("## 5. The selected row, by its colour", "highlight"),
    ("## 6. Another size of the window", "sizes"),
    ("## 7. A click on an entry", "click"),
    ("## 8. A screen with a clock or a spinner", "clock"),
    ("## 9. Quitting, Ctrl+C and a crash", "end"),
    ("## 10. A program that remembers something", "remembers"),
];
/// The one with a program of its own, which another page explains.
const OTHER_LANGUAGE: &str = "## 11. A program that is not written in Rust";

#[test]
fn every_test_on_the_page_is_a_file_that_runs_here() {
    for (heading, file) in RECIPES {
        let path = format!("fixtures/cookbook/tests/recipes/{file}.rs");
        assert_eq!(
            page::blocks(PAGE, heading, "rust"),
            [page::read(&path)],
            "{PAGE}, {heading}: not what is in {path}"
        );
    }
    let same = "## 3. Press keys and check the answer";
    assert_eq!(
        page::blocks(PAGE, OTHER_LANGUAGE, "rust"),
        page::blocks("docs/ANY-LANGUAGE.md", same, "rust"),
        "{PAGE}, {OTHER_LANGUAGE}: not what is in docs/ANY-LANGUAGE.md"
    );
}

/// A file without a heading would run and be shown nowhere, and a heading
/// without a file would show what nothing runs.
#[test]
fn no_recipe_is_left_out() {
    let text = page::read(PAGE);
    let headings: Vec<&str> = text.lines().filter(|l| l.starts_with("## ")).collect();
    let mut expected: Vec<&str> = RECIPES.iter().map(|(heading, _)| *heading).collect();
    expected.push(OTHER_LANGUAGE);
    assert_eq!(headings, expected);

    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/recipes");
    let mut files: Vec<String> = std::fs::read_dir(folder)
        .expect("the folder with the recipes")
        .map(|entry| entry.expect("an entry of it").path())
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .filter(|name| name != "main")
        .collect();
    files.sort();
    let mut shown: Vec<&str> = RECIPES.iter().map(|(_, file)| *file).collect();
    shown.sort_unstable();
    assert_eq!(files, shown);
}

/// The tests on the skill's own pages are files that run here as well.
#[test]
fn the_tests_of_the_skill_run_here_too() {
    for (path, heading, file) in [
        ("SKILL.md", "## The usual shape of a test", "usual"),
        (
            "references/api.md",
            "## A complete test with many of them",
            "screen",
        ),
    ] {
        let path = format!("skills/termlens/{path}");
        let file = format!("fixtures/cookbook/tests/skill/{file}.rs");
        assert_eq!(
            page::blocks(&path, heading, "rust"),
            [page::read(&file)],
            "{path}, {heading}: not what is in {file}"
        );
    }
}

/// The one screen that the page shows under `heading`, without what is
/// blank at its end.
#[track_caller]
fn shown(heading: &str) -> String {
    let screens = page::blocks(PAGE, heading, "text");
    assert_eq!(screens.len(), 1, "{PAGE}, {heading}: one screen each");
    screens[0].trim_end().to_owned()
}

#[track_caller]
fn assert_shown(heading: &str, screen: &Screen) {
    assert_eq!(shown(heading), screen.text().trim_end(), "{heading}");
}

fn start() -> termlens::Result<Terminal> {
    let mut t = termlens::bin!("myapp", size(50, 8))?;
    t.wait_until(|s| s.contains("> Buy milk") && s.contains("q quit"))?;
    Ok(t)
}

#[test]
fn the_screens_of_the_list() -> termlens::Result<()> {
    let mut t = start()?;
    let first = t.screen();
    let shown_first = page::blocks(PAGE, "# Cookbook", "text");
    assert_eq!(shown_first[0].trim_end(), first.text().trim_end());

    // 2: a key, and what goes wrong: the text was there before it.
    assert!(first.contains("Call Ada"));
    t.send(Key::Down)?;
    let second = t.wait_until(|s| s.contains("> Call Ada"))?;
    // 5: the same screen, as it is saved.
    let saved = second.with_styles().to_string();
    assert_eq!(shown(RECIPES[4].0), saved.trim_end());
    t.send(Key::Char('d'))?;
    assert_shown(RECIPES[1].0, &t.wait_until(|s| s.contains("2 open"))?);

    // 6: a narrow window.
    let mut t = termlens::bin!("myapp", size(30, 8))?;
    t.wait_until(|s| s.contains("> Buy milk"))?;
    t.send(Key::Down)?;
    let narrow = t.wait_until(|s| s.contains("> Call Ada"))?;
    assert_shown(RECIPES[5].0, &narrow);
    Ok(())
}

#[test]
fn the_screen_of_the_form_and_its_enter_key() -> termlens::Result<()> {
    let mut t = start()?;
    t.send(Key::Char('a'))?;
    t.send_str("Feed the cats")?;
    let typed = t.wait_until(|s| s.contains("New task: Feed the cats"))?;
    assert_shown(RECIPES[2].0, &typed);

    // What goes wrong: a line feed is Ctrl+J and not Enter. The `!` after it
    // shows that it has been read.
    t.send_str("\n!")?;
    t.wait_until(|s| s.contains("New task: Feed the cats!"))?;
    Ok(())
}

#[test]
fn the_screens_that_are_not_a_list() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["list"]))?;
    t.wait_exit()?;
    assert_shown(RECIPES[0].0, &t.screen());

    let mut t = termlens::bin!("myapp", args(["login"]))?;
    t.wait_until(|s| s.contains("Password:"))?;
    t.send_str("opensesame\r")?;
    t.wait_exit()?;
    assert_shown(RECIPES[3].0, &t.screen());
    Ok(())
}

#[test]
fn the_screen_after_a_click_and_the_row_next_to_it() -> termlens::Result<()> {
    let mut t = start()?;
    let screen = t.wait_until(|s| s.mouse_mode() != MouseMode::None)?;
    let (row, col) = screen.find("Water the plants").expect("the third task");

    // What goes wrong: with the two swapped, the click hits another task.
    t.click(row, col)?;
    t.wait_until(|s| s.contains("> Call Ada"))?;

    t.click(col, row)?;
    let clicked = t.wait_until(|s| s.contains("> Water the plants"))?;
    assert_shown(RECIPES[6].0, &clicked);
    Ok(())
}

#[test]
fn the_screen_with_the_clock() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--clock"]), size(50, 8))?;
    let screen = t.wait_until(|s| s.contains("q quit"))?;
    let digits = |text: &str| -> String {
        let hide = |c: char| if c.is_ascii_digit() { '9' } else { c };
        text.chars().map(hide).collect()
    };
    assert_eq!(
        digits(&shown(RECIPES[7].0)),
        digits(screen.text().trim_end())
    );
    Ok(())
}

#[test]
fn the_screen_of_the_question_and_the_home_folder_it_finds() -> termlens::Result<()> {
    let home = tempfile::tempdir()?;
    let mut t = termlens::bin!(
        "myapp",
        args(["hello"]),
        env("HOME", home.path()),
        env("USERPROFILE", home.path())
    )?;
    t.wait_until(|s| s.contains("Who are you?"))?;
    t.send_str("Ada\r")?;
    t.wait_exit()?;
    assert_shown(RECIPES[9].0, &t.screen());

    // What goes wrong: with neither variable it finds a folder all the same.
    // Nothing is written there.
    let mut t = termlens::bin!("myapp", args(["--home"]))?;
    t.wait_until(|s| s.contains("my home folder:"))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

const FAILURES: &str = "docs/WHEN-A-TEST-FAILS.md";

/// A wait that gives up, as the page prints it.
#[test]
fn the_failure_on_the_page_about_failures() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--miscount"]), size(50, 8))?;
    t.wait_until(|s| s.contains("q quit"))?;
    t.send(Key::Down)?;
    t.send(Key::Char('d'))?;
    t.wait_until(|s| s.contains("(done)"))?;
    let error = t
        .wait_until_for(|s| s.contains("2 open"), Duration::from_millis(100))
        .expect_err("it counts wrong");

    // The time it was given, and the place of the wait, are the page's own.
    let shown = &page::blocks(FAILURES, "# When a test fails", "text")[0];
    let (first, rest) = shown.split_once('\n').expect("more than one line");
    let printed = format!("Error: {error}");
    let (first_printed, rest_printed) = printed.split_once('\n').expect("the screen");
    let first = first.replace("after 5s", "after 100ms");
    let without_place = |line: &str| line.rsplit_once(" (").map(|(text, _)| text.to_owned());
    assert_eq!(without_place(&first), without_place(first_printed));
    assert!(first.ends_with(" (tests/tasks.rs:9)"), "{first}");
    assert_eq!(rest.trim_end(), rest_printed.trim_end());
    Ok(())
}

/// The screen that the page explains, without its notes.
#[test]
fn the_saved_screen_on_the_page_about_failures() {
    let explained = &page::blocks(FAILURES, "## How to read a saved screen", "text")[0];
    assert_eq!(page::without_notes(explained), shown(RECIPES[4].0));
}

/// The screen that the page about the format explains. Whether that page is
/// right about it is for `crates/termlens/tests/snapshot_format.rs` to say.
#[test]
fn the_saved_screen_on_the_page_about_the_format() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", size(30, 6))?;
    t.wait_until(|s| s.contains("> Buy milk") && s.contains("q quit"))?;
    t.send(Key::Char('a'))?;
    t.send_str("Bread")?;
    let typed = t.wait_until(|s| s.contains("New task: Bread"))?;
    let explained = &page::blocks("docs/SNAPSHOT-FORMAT.md", "## The text format", "text")[0];
    assert_eq!(
        page::without_notes(explained),
        typed.with_styles().to_string().trim_end()
    );
    Ok(())
}
