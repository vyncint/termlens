//! The tables of a page under `docs/`, for the tests that hold a page to what
//! termlens does: each names a row word for word beside the check of it. A row
//! that is added, dropped or reworded fails there until the check follows it.

#![allow(dead_code)] // not every test binary uses every helper

use std::collections::VecDeque;

/// A file of the repository, by its path from the root.
pub(crate) fn read(path: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    // A checkout on Windows can have both characters at the end of a line.
    text.replace("\r\n", "\n")
}

/// The lines of `page` between `heading` and the next heading of its level or
/// above.
pub(crate) fn section(page: &str, heading: &str) -> Vec<String> {
    let level = heading.bytes().take_while(|&b| b == b'#').count();
    let ends = |line: &str| {
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        (1..=level).contains(&hashes) && line[hashes..].starts_with(' ')
    };
    let lines: Vec<String> = read(page)
        .lines()
        .skip_while(|line| *line != heading)
        .skip(1)
        .take_while(|line| !ends(line))
        .map(str::to_owned)
        .collect();
    assert!(!lines.is_empty(), "{page} is missing {heading}");
    lines
}

/// The code blocks of `page` under `heading` that are marked as `language`.
pub(crate) fn blocks(page: &str, heading: &str, language: &str) -> Vec<String> {
    let fence = format!("```{language}");
    let mut blocks = Vec::new();
    let mut lines = section(page, heading).into_iter();
    while let Some(line) = lines.next() {
        if !line.starts_with("```") {
            continue;
        }
        let block = lines.by_ref().take_while(|line| line != "```");
        let block: String = block.map(|line| line + "\n").collect();
        if line == fence {
            blocks.push(block);
        }
    }
    blocks
}

/// Checks that the first line of `text` reads like the first code of `cell`,
/// in which `…` stands for a part that is left out. Behind it can only be the
/// place of the call.
#[track_caller]
pub(crate) fn assert_reads(cell: &str, text: &str) {
    let text = text.lines().next().unwrap_or_default();
    let ticks = cell.bytes().take_while(|&b| b == b'`').count();
    assert!(ticks > 0, "no code at the start of {cell}");
    let fence = &cell[..ticks];
    let code = cell[ticks..].split(fence).next().unwrap_or_default();
    let mut rest = text;
    for (n, part) in code.split('…').map(str::trim).enumerate() {
        let at = rest.find(part);
        let at = at.unwrap_or_else(|| panic!("{code}\n  no {part:?} in\n{text}"));
        assert!(n > 0 || at == 0, "{code}\n  not the start of\n{text}");
        rest = &rest[at + part.len()..];
    }
    let whole = rest.is_empty() || rest.starts_with(" (");
    assert!(
        whole || code.ends_with('…'),
        "{code}\n  leaves out {rest:?}"
    );
}

/// The rows of one table of a page that no check has named yet.
pub(crate) struct Table {
    page: String,
    rows: VecDeque<Vec<String>>,
}

impl Table {
    /// The table under `heading` in `page`, without its header.
    pub(crate) fn under(page: &str, heading: &str) -> Self {
        let rows = section(page, heading)
            .iter()
            .filter(|line| line.starts_with('|'))
            .skip(2) // the header and the line below it
            .map(|line| {
                // `\|` is a pipe in the text of a cell.
                let line = line.replace("\\|", "\u{1}");
                let cells = line.trim_matches('|').split('|');
                cells
                    .map(|cell| cell.trim().replace('\u{1}', "|"))
                    .collect()
            })
            .collect();
        Self {
            page: page.to_owned(),
            rows,
        }
    }

    /// The next row, whatever it says.
    #[track_caller]
    pub(crate) fn next(&mut self) -> Vec<String> {
        self.rows
            .pop_front()
            .unwrap_or_else(|| panic!("{} has fewer rows than are checked here", self.page))
    }

    /// The next row, which says `cells`.
    #[track_caller]
    pub(crate) fn row(&mut self, cells: &[&str]) {
        assert_eq!(
            self.next(),
            cells,
            "{} (left) and the check at this line (right) differ",
            self.page
        );
    }

    /// There is no row left that nothing checks.
    #[track_caller]
    pub(crate) fn end(self) {
        assert!(
            self.rows.is_empty(),
            "{} has rows that nothing here checks: {:?}",
            self.page,
            self.rows
        );
    }
}
