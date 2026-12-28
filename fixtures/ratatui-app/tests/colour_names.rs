//! The colour table of `docs/CHEATSHEET.md` says which number each colour of
//! ratatui and of crossterm has in a saved screen, and the two libraries give
//! the same word to different colours. So both are asked here, by the names
//! on the page (#1022). `crates/termlens/tests/cheatsheet.rs` has the rest of
//! the page, and that termlens reads `38;5;n` as colour number `n`.

use ratatui::backend::IntoCrossterm;
use ratatui::crossterm::style::{self as crossterm, force_color_output, SetForegroundColor};
use ratatui::crossterm::Command;
use ratatui::style as ratatui_style;

/// Colours with their names, each name spelled by the colour itself.
macro_rules! named {
    ($library:ident: $($name:ident)*) => {
        [$((stringify!($name), $library::Color::$name)),*]
    };
}

/// The escape sequence a program writes to select `color`.
fn select(color: crossterm::Color) -> String {
    let mut written = String::new();
    SetForegroundColor(color)
        .write_ansi(&mut written)
        .expect("a String takes everything");
    written
}

#[test]
fn every_colour_name_on_the_cheat_sheet_has_the_number_beside_it() {
    // crossterm writes no colour at all where NO_COLOR is set.
    force_color_output(true);

    let ratatui = named!(ratatui_style:
        Black Red Green Yellow Blue Magenta Cyan Gray
        DarkGray LightRed LightGreen LightYellow LightBlue LightMagenta LightCyan White);
    let crossterm = named!(crossterm:
        Black DarkRed DarkGreen DarkYellow DarkBlue DarkMagenta DarkCyan Grey
        DarkGrey Red Green Yellow Blue Magenta Cyan White);

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/CHEATSHEET.md");
    let page = std::fs::read_to_string(path).expect("the cheat sheet");
    let cells: Vec<&str> = page
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('|').map(str::trim))
        .collect();

    for (number, (ratatui, crossterm)) in ratatui.into_iter().zip(crossterm).enumerate() {
        let selected = format!("\x1b[38;5;{number}m");
        assert_eq!(select(ratatui.1.into_crossterm()), selected, "{ratatui:?}");
        assert_eq!(select(crossterm.1), selected, "{crossterm:?}");

        // The page: number, colour, name in ratatui, name in crossterm.
        let number = number.to_string();
        let names = [ratatui.0, crossterm.0].map(|name| format!("`{name}`"));
        assert!(
            cells
                .windows(4)
                .any(|row| row[0] == number && row[2..] == names),
            "docs/CHEATSHEET.md should give {names:?} the number {number}"
        );
    }
}
