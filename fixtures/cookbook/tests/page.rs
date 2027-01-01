//! Holds `docs/COOKBOOK.md` to this package. Its tests are the files in
//! `tests/recipes/`, word for word, so what a reader copies is what CI runs.
//! Its screens are what `myapp` draws. And what it says goes wrong does go
//! wrong, where `myapp` can show it.

use termlens::{Key, MouseMode, Screen, Terminal};

#[path = "../../../crates/termlens/tests/common/page.rs"]
mod page;

const PAGE: &str = "docs/COOKBOOK.md";

/// The headings of the page, in their order, and the file that each shows.
const RECIPES: [(&str, &str); 9] = [
    ("## 1. A command that prints something and ends", "prints"),
    ("## 2. What a key changes", "keys"),
    ("## 3. A form: type, correct, send off", "form"),
    ("## 4. A password", "password"),
    ("## 5. The selected row, by its colour", "highlight"),
    ("## 6. Another size of the window", "sizes"),
    ("## 7. A click on an entry", "click"),
    ("## 8. A screen with a clock or a spinner", "clock"),
    ("## 9. Quitting, Ctrl+C and a crash", "end"),
];
/// The one with a program of its own, which another page explains.
const OTHER_LANGUAGE: &str = "## 10. A program that is not written in Rust";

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
#[cfg_attr(windows, ignore = "the Windows console passes no clicks on")]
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
