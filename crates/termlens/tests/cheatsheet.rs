//! Exercises every table in `docs/CHEATSHEET.md` against the real harness so
//! the cheat sheet cannot drift from the implementation (#1022).
//!
//! Each test names a row of the page, word for word, beside the check of what
//! the row says. A row that is added, dropped or reworded fails here until the
//! check follows it. The names in ratatui and crossterm are checked in
//! `fixtures/ratatui-app/tests/colour_names.rs`, which has those crates.

use std::collections::{HashSet, VecDeque};
use std::panic::{catch_unwind, UnwindSafe};
use std::time::{Duration, Instant};

use termlens::{Color, Error, Key, Scroll, Terminal, TerminalBuilder};

mod common;
use common as util;

/// A file of the repository, by its path from the root.
fn read(path: &str) -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The lines of the page between `heading` and the heading after it.
fn section(heading: &str) -> Vec<String> {
    let lines: Vec<String> = read("docs/CHEATSHEET.md")
        .lines()
        .skip_while(|line| *line != heading)
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .map(str::to_owned)
        .collect();
    assert!(!lines.is_empty(), "docs/CHEATSHEET.md is missing {heading}");
    lines
}

/// The rows of one table of the page that no check has named yet.
struct Table(VecDeque<Vec<String>>);

impl Table {
    fn under(heading: &str) -> Self {
        Self(
            section(heading)
                .iter()
                .filter(|line| line.starts_with('|'))
                .skip(2) // the header and the line below it
                .map(|line| {
                    let cells = line.trim_matches('|').split('|');
                    cells.map(|cell| cell.trim().to_owned()).collect()
                })
                .collect(),
        )
    }

    /// The next row, whatever it says.
    #[track_caller]
    fn next(&mut self) -> Vec<String> {
        self.0
            .pop_front()
            .expect("docs/CHEATSHEET.md has fewer rows than are checked here")
    }

    /// The next row, which says `cells`.
    #[track_caller]
    fn row(&mut self, cells: &[&str]) {
        assert_eq!(
            self.next(),
            cells,
            "docs/CHEATSHEET.md (left) and the check at this line (right) differ"
        );
    }

    /// There is no row left that nothing checks.
    #[track_caller]
    fn end(self) {
        assert!(
            self.0.is_empty(),
            "docs/CHEATSHEET.md has rows that nothing here checks: {:?}",
            self.0
        );
    }
}

/// Building or encoding a key panics rather than sending something else.
#[track_caller]
fn refused(key: impl FnOnce() -> Vec<u8> + UnwindSafe) {
    if let Ok(bytes) = catch_unwind(key) {
        panic!("the page calls this key impossible, and it encodes as {bytes:?}");
    }
}

#[test]
fn cheatsheet_doc_and_links_exist() {
    let readme = read("README.md");
    let skill = read("skills/termlens/SKILL.md");
    // The address in full: crates.io shows the README, and the skill is
    // installed as a single file, so a path would lead nowhere from either.
    let address = "(https://github.com/vyncint/termlens/blob/main/docs/CHEATSHEET.md)";
    assert!(
        readme.contains(address),
        "README.md should link docs/CHEATSHEET.md"
    );
    assert!(
        readme.contains("1,000 rows by default"),
        "README.md should state that 1,000 scrollback rows is a default"
    );
    assert!(
        skill.contains(address),
        "skills/termlens/SKILL.md should link docs/CHEATSHEET.md"
    );
}

#[test]
fn cheatsheet_keys_table() -> termlens::Result<()> {
    let mut page = Table::under("## Keys");

    // A letter and a text, each in its own call. The terminal echoes what is
    // typed, and the program gives the line back once Enter has ended it.
    page.row(&["a letter", "`t.send(Key::Char('j'))?`"]);
    page.row(&[
        "a text",
        "`t.send_str(\"Ada\")?`, and Enter as a key of its own: \
         `\\n` in the text is not the Enter key",
    ]);
    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send(Key::Char('j'))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.find_all("jAda").len() == 2)?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    page.row(&[
        "Enter, Esc, Tab, Shift+Tab, Backspace, Delete, Insert",
        "`Key::Enter`, `Key::Esc`, `Key::Tab`, `Key::BackTab`, `Key::Backspace`, \
         `Key::Delete`, `Key::Insert`",
    ]);
    page.row(&[
        "arrows, Home, End, Page Up, Page Down, F1 to F12",
        "`Key::Up`, `Key::Down`, `Key::Left`, `Key::Right`, `Key::Home`, `Key::End`, \
         `Key::PageUp`, `Key::PageDown`, `Key::F(5)`",
    ]);
    page.row(&["Ctrl+C, Alt+x", "`Key::Ctrl('c')`, `Key::Alt('x')`"]);
    let keys: [(Key, &[u8]); 20] = [
        (Key::Char('j'), b"j"),
        (Key::Enter, b"\r"),
        (Key::Esc, b"\x1b"),
        (Key::Tab, b"\t"),
        (Key::BackTab, b"\x1b[Z"),
        (Key::Backspace, b"\x7f"),
        (Key::Delete, b"\x1b[3~"),
        (Key::Insert, b"\x1b[2~"),
        (Key::Up, b"\x1b[A"),
        (Key::Down, b"\x1b[B"),
        (Key::Left, b"\x1b[D"),
        (Key::Right, b"\x1b[C"),
        (Key::Home, b"\x1b[H"),
        (Key::End, b"\x1b[F"),
        (Key::PageUp, b"\x1b[5~"),
        (Key::PageDown, b"\x1b[6~"),
        (Key::F(1), b"\x1bOP"),
        (Key::F(12), b"\x1b[24~"),
        (Key::Ctrl('c'), b"\x03"),
        (Key::Alt('x'), b"\x1bx"),
    ];
    for (key, bytes) in keys {
        assert_eq!(key.encode(), bytes, "{key:?}");
    }
    refused(|| Key::F(0).encode());
    refused(|| Key::F(13).encode());

    page.row(&[
        "Ctrl, Alt or Shift with an arrow, Home, End, Page, Insert, Delete or F key",
        "`Key::Right.ctrl()`, `Key::Up.shift()`, `Key::F(5).ctrl().shift()`",
    ]);
    let special = [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::Insert,
        Key::Delete,
    ];
    for key in special.into_iter().chain((1..=12).map(Key::F)) {
        let sent = HashSet::from([
            key.encode(),
            key.ctrl().encode(),
            key.alt().encode(),
            key.shift().encode(),
            key.ctrl().shift().encode(),
        ]);
        assert_eq!(sent.len(), 5, "two chords of {key:?} send the same bytes");
    }
    assert_eq!(Key::Right.ctrl().encode(), b"\x1b[1;5C");
    assert_eq!(Key::Up.shift().encode(), b"\x1b[1;2A");
    assert_eq!(Key::F(5).ctrl().shift().encode(), b"\x1b[15;6~");

    // `cheatsheet_enter_raw_bytes` reads the two bytes back from a program.
    page.row(&[
        "Alt+Enter",
        "`t.send_str(\"\\x1b\\r\")?` (`Key::Enter.alt()` compiles and panics)",
    ]);
    refused(|| Key::Enter.alt().encode());

    page.row(&[
        "a key right after Esc",
        "wait for what Esc does first. Without a gap, the two arrive as Alt+key. \
         If Esc changes nothing you can see: \
         `t.send_after(Duration::from_millis(50), Key::Char('j'))?`",
    ]);
    assert_eq!(
        [Key::Esc.encode(), Key::Char('j').encode()].concat(),
        Key::Alt('j').encode()
    );
    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    let asked = Instant::now();
    t.send_after(Duration::from_millis(50), Key::Char('j'))?;
    assert!(asked.elapsed() >= Duration::from_millis(50));
    t.send(Key::Enter)?;
    t.wait_until(|s| s.row_text(1).contains('j'))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    page.row(&["pasted text", "`t.paste(\"…\")?`"]);
    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.paste("pasted")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("pasted"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    page.row(&[
        "Ctrl+1, Ctrl+Enter, Shift+Enter",
        "not possible: a classic terminal has no code for them",
    ]);
    refused(|| Key::Ctrl('1').encode());
    refused(|| Key::Enter.ctrl().encode());
    refused(|| Key::Enter.shift().encode());

    page.end();
    Ok(())
}

/// What the program reads for Alt+Enter, for `\n` in a text and for Enter.
#[test]
fn cheatsheet_enter_raw_bytes() -> termlens::Result<()> {
    let mut t = util::emit(&[
        "--raw-mode",
        "--no-icrnl",
        "ready",
        "NL",
        "--read-hex",
        "4",
        "NL",
        "--wait-for",
        "done",
    ])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send_str("\x1b\r")?;
    t.send_str("\n")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("1b0d0a0d"))?;
    t.send_str("done\n")?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The picture is the screen it stands for, and both orders name its `X`.
#[test]
fn cheatsheet_coordinates_table() -> termlens::Result<()> {
    let dots = ".".repeat(20);
    let mut steps: Vec<String> = Vec::new();
    for row in 1..=4 {
        steps.extend(["--csi".into(), format!("{row};1H"), dots.clone()]);
    }
    // Place `X` at row 2, column 10 (1-based CSI 3;11H) in a 20x4 grid.
    steps.extend(["--csi", "3;11H", "X", "--wait"].map(String::from));
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let mut t = util::spawn_emit(Terminal::builder().size(20, 4), &steps)?;
    // Windows' own console paints the rows from the top, so the `X` is not
    // the last of it.
    t.wait_until(|s| s.contains("X") && s.row_text(3) == dots && s.cursor().1 == 11)?;
    let screen = t.screen();

    // The columns' names, their marks, then the four rows of the screen.
    let picture: Vec<Vec<char>> = section("## Row or column first?")
        .iter()
        .skip_while(|line| *line != "```text")
        .skip(1)
        .take_while(|line| *line != "```")
        .map(|line| line.chars().collect())
        .collect();
    assert_eq!(picture.len(), 6, "{picture:?}");
    let grid = picture[2].len() - 20;
    for (row, line) in (0u16..4).zip(&picture[2..]) {
        let (name, cells) = line.split_at(grid);
        let name: String = name.iter().collect();
        assert!(name.contains(&format!("row {row} ")), "row {row}: {name:?}");
        assert_eq!(cells.iter().collect::<String>(), screen.row_text(row));
    }
    for column in [0, 10] {
        let name: String = picture[0][grid + column..].iter().collect();
        assert!(
            name.starts_with(&format!("column {column}")) && picture[1][grid + column] == '│',
            "the picture marks another column as column {column}"
        );
    }

    let mut page = Table::under("## Row or column first?");
    page.row(&[
        "row first",
        "a cell you look up: `find(\"X\") == Some((2, 10))`, `cell(2, 10)`, `cursor()`",
    ]);
    assert_eq!(screen.find("X"), Some((2, 10)));
    assert_eq!(screen.cell(2, 10).map(|c| c.contents()), Some("X"));
    let (cursor_row, cursor_col, _) = screen.cursor();
    assert_eq!((cursor_row, cursor_col), (2, 11));

    // `cheatsheet_mouse_coordinates_are_column_first` clicks and scrolls.
    page.row(&[
        "column first",
        "the mouse, sizes and rectangles: `click(10, 2)`, `scroll(10, 2, …)`, \
         `size(20, 4)`, `resize(20, 4)`, `rect_text(10..11, 2..3)`",
    ]);
    assert_eq!(screen.size(), (20, 4));
    assert_eq!(screen.rect_text(10..11, 2..3), "X");
    t.resize(24, 6)?;
    t.wait_until(|s| s.size() == (24, 6))?;
    t.resize(20, 4)?;
    t.wait_until(|s| s.size() == (20, 4))?;
    page.end();

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn cheatsheet_mouse_coordinates_are_column_first() -> termlens::Result<()> {
    // Enable normal mouse tracking + SGR encoding so clicks and scrolls report
    // `ESC [ < b ; col ; row M` (1-based).
    let mut t = util::spawn_emit(
        Terminal::builder().size(20, 4),
        &[
            "--raw-mode",
            "--csi",
            "?1000h",
            "--csi",
            "?1006h",
            "ready",
            "NL",
            "--read",
            "20",
            "NL",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("ready") && s.mouse_mode() != termlens::MouseMode::None)?;

    // `click(10, 2)` is column 10, row 2 -> 1-based `11;3`.
    t.click(10, 2)?;
    t.wait_until(|s| s.contains("E[<0;11;3M") && s.contains("E[<0;11;3m"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = util::spawn_emit(
        Terminal::builder().size(20, 4),
        &[
            "--raw-mode",
            "--csi",
            "?1000h",
            "--csi",
            "?1006h",
            "ready",
            "NL",
            "--read",
            "11",
            "NL",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("ready") && s.mouse_mode() != termlens::MouseMode::None)?;

    // `scroll(10, 2, Scroll::Down)` is also column 10, row 2 -> 1-based `11;3`.
    t.scroll(10, 2, Scroll::Down)?;
    t.wait_until(|s| s.contains("E[<65;11;3M"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn cheatsheet_colours_table() -> termlens::Result<()> {
    // The colours in the order the escape codes number them.
    let names = [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "light grey",
        "dark grey",
        "bright red",
        "bright green",
        "bright yellow",
        "bright blue",
        "bright magenta",
        "bright cyan",
        "white",
    ];
    let mut page = Table::under("## Colours in a saved screen");
    for number in 0..8 {
        let row = page.next();
        for (cells, number) in [(&row[..2], number), (&row[5..7], number + 8)] {
            assert_eq!(cells, [number.to_string(), names[number].to_owned()]);
        }
    }
    page.end();

    // Emit each by its own code, 0..=7 (SGR 30..=37) and 8..=15 (SGR 90..=97),
    // then by its number in the palette, then RGB #1e1e2e and a background.
    let codes = (30..=37).chain(90..=97).map(|code| format!("{code}m"));
    let numbers = (0..16).map(|number| format!("38;5;{number}m"));
    let mut steps: Vec<String> = Vec::new();
    for code in codes.chain(numbers) {
        steps.extend(["--csi".into(), code, "A".into()]);
    }
    steps.extend(["--csi", "38;2;30;30;46m", "R", "--csi", "0;41m", "B"].map(String::from));
    steps.extend(["--csi", "0m", "!", "--wait"].map(String::from));

    let step_refs: Vec<&str> = steps.iter().map(String::as_str).collect();
    let mut t = util::emit(&step_refs)?;
    t.wait_until(|s| s.contains("!"))?;
    let screen = t.screen();

    for col in 0u8..32 {
        let cell = screen.cell(0, u16::from(col)).expect("colour cell exists");
        assert_eq!(cell.style().fg, Color::Indexed(col % 16), "column {col}");
    }

    // Specific callouts from the prose around the colour table.
    assert_eq!(screen.cell(0, 6).unwrap().style().fg, Color::Indexed(6));
    assert_eq!(
        screen.cell(0, 32).unwrap().style().fg,
        Color::Rgb(0x1e, 0x1e, 0x2e)
    );
    let styled = screen.with_styles().to_string();
    for token in ["fg=6", "bg=1", "fg=#1e1e2e"] {
        assert!(styled.contains(token), "expected {token} in:\n{styled}");
    }

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// What the program prints for each of `names`, spawned from `builder`.
fn environment(builder: TerminalBuilder, names: &[&str]) -> termlens::Result<String> {
    let mut steps: Vec<String> = Vec::new();
    for name in names {
        steps.extend([format!("{name}="), "--env".into(), (*name).into()]);
        steps.push("NL".into());
    }
    steps.extend(["DONE".into(), "--wait".into()]);
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let mut t = util::spawn_emit(builder, &steps)?;
    t.wait_until(|s| s.contains("DONE"))?;
    // A long PATH may have scrolled the first lines off the screen.
    let printed = t.screen().full_text();
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(printed)
}

/// The machine that runs this may set none of these variables, so the test
/// runs itself again with all of them set, and that run is the one that
/// spawns (as in `columns_and_lines_are_not_inherited_but_can_be_set`).
#[test]
fn cheatsheet_environment_table() -> termlens::Result<()> {
    const NAME: &str = "cheatsheet_environment_table";
    const CHILD: &str = "TERMLENS_CHEATSHEET_CHILD";
    let yours = [
        ("SHELL", "/bin/yours"),
        ("HOME", "/home/yours"),
        ("LANG", "yours.UTF-8"),
        ("NO_COLOR", "yours"),
        ("COLORTERM", "yours"),
        (CHILD, "yours"),
    ];
    if std::env::var_os(CHILD).is_none() {
        let out = util::rerun_self(&["emit"])?
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .envs(yours)
            .envs([("TERM", "yours"), ("COLUMNS", "200"), ("LINES", "50")])
            .output()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{}\n{stdout}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        return Ok(());
    }

    let mut names = vec!["TERM", "COLUMNS", "LINES", "PATH"];
    names.extend(yours.map(|(name, _)| name));
    let inherited = environment(Terminal::builder(), &names)?;
    let cleared = environment(Terminal::builder().env_clear(), &names)?;
    let has = |printed: &str, line: &str| {
        assert!(printed.lines().any(|l| l == line), "{line}:\n{printed}");
    };

    let mut page = Table::under("## What the program sees of your environment");
    page.row(&["`TERM`", "`xterm-256color`", "`xterm-256color`"]);
    has(&inherited, "TERM=xterm-256color");
    has(&cleared, "TERM=xterm-256color");

    page.row(&["`SHELL`", "yours", "`/bin/sh`"]);
    has(&inherited, "SHELL=/bin/yours");
    has(&cleared, "SHELL=/bin/sh");

    page.row(&[
        "`COLUMNS`, `LINES`",
        "not set: the size comes from the terminal",
        "not set",
    ]);
    for printed in [&inherited, &cleared] {
        has(printed, "COLUMNS=unset");
        has(printed, "LINES=unset");
    }

    page.row(&[
        "`PATH`, `HOME`, `LANG`, `NO_COLOR`, `COLORTERM`, all others",
        "yours",
        "not set",
    ]);
    assert!(!inherited.contains("PATH=unset"), "{inherited}");
    has(&cleared, "PATH=unset");
    for (name, value) in &yours[1..] {
        has(&inherited, &format!("{name}={value}"));
        has(&cleared, &format!("{name}=unset"));
    }

    // `bin!` takes the same call: `fixtures/hello-tui/tests/bin_macro.rs`,
    // since only a package that has a binary can use the macro.
    page.row(&[
        "to set one",
        "`.env(\"NO_COLOR\", \"1\")`",
        "`bin!(\"app\", env(\"NO_COLOR\", \"1\"))`",
    ]);
    let builder = Terminal::builder().env("NO_COLOR", "1");
    has(&environment(builder, &["NO_COLOR"])?, "NO_COLOR=1");
    let builder = Terminal::builder().env_clear().env("NO_COLOR", "1");
    has(&environment(builder, &["NO_COLOR"])?, "NO_COLOR=1");

    page.end();
    Ok(())
}

#[test]
fn cheatsheet_limits_and_defaults_table() -> termlens::Result<()> {
    let mut page = Table::under("## Limits, and how to change them");
    // A builder's own account of itself, for what takes long to show.
    let holds = |builder: TerminalBuilder, field: &str| {
        let builder = format!("{builder:?}");
        assert!(builder.contains(field), "{field}: {builder}");
    };

    // Size default is 80x24; 2..=1000 per axis is enforced.
    page.row(&[
        "size of the screen",
        "`80x24`",
        "`size(cols, rows)`, 2 to 1,000 each",
    ]);
    for (cols, rows) in [(1, 24), (80, 1), (1001, 24), (80, 1001)] {
        assert!(matches!(
            Terminal::builder()
                .size(cols, rows)
                .spawn(util::fixture_bin("emit")),
            Err(Error::Size { .. })
        ));
    }
    for (cols, rows) in [(2, 2), (1000, 2), (2, 1000)] {
        let mut t = util::spawn_emit(Terminal::builder().size(cols, rows), &["--wait"])?;
        assert_eq!(t.screen().size(), (cols, rows));
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    let mut t = util::emit(&["ready", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    assert_eq!(t.screen().size(), (80, 24));

    // `wait_until_for` overrides the per-call deadline.
    page.row(&[
        "time a wait may take",
        "5 s",
        "`timeout(…)` for all, `wait_until_for(…, time)` for one",
    ]);
    holds(Terminal::builder(), "timeout: 5s");
    let err = t.wait_until_for(|s| s.contains("never appears"), Duration::from_millis(40));
    assert!(matches!(err, Err(Error::Timeout { .. })));

    // `snapshot_after` and `wait_stable` return a settled `Screen`.
    page.row(&[
        "rest that `snapshot_after` and `assert_screen_snapshot!` ask for",
        "100 ms after the last change or the last input",
        "fixed; `wait_stable(time)` lets you choose",
    ]);
    let settled = t.snapshot_after(|s| s.contains("ready"))?;
    assert!(settled.contains("ready"));
    let input = Instant::now();
    t.send(Key::Char('x'))?;
    t.snapshot_after(|s| s.contains("ready"))?;
    assert!(input.elapsed() >= Duration::from_millis(100));
    let stable = t.wait_stable(Duration::from_millis(30))?;
    assert!(stable.contains("ready"));
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // How long a rest they ask for, they say when they cannot have it. This
    // program never ends the synchronized update it begins, so its screen
    // never settles; Windows' own console ends the update for it.
    #[cfg(any(unix, newer_conpty))]
    {
        let rest = "the screen to hold still for 100ms";
        let builder = Terminal::builder().timeout(Duration::from_millis(20));
        let mut t = util::spawn_emit(builder, &["--csi", "?2026h", "ready", "--wait"])?;
        t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(5))?;
        let err = t.snapshot_after(|s| s.contains("ready")).unwrap_err();
        assert!(err.to_string().contains(rest), "{err}");
        #[cfg(feature = "insta")]
        {
            // It fails before it has a screen, so it writes no snapshot.
            let mut snapshot = || -> termlens::Result<()> {
                termlens::assert_screen_snapshot!(t);
                Ok(())
            };
            let err = snapshot().unwrap_err();
            assert!(err.to_string().contains(rest), "{err}");
        }
        t.send(Key::Enter)?;
        assert!(t.wait_exit_for(Duration::from_secs(5))?.success());
    }

    // Scrollback defaults to 1,000 text-only rows; `scrollback(n)` and
    // `scrollback_styles(true)` change both.
    page.row(&[
        "lines kept after they have left the window",
        "1,000, text only",
        "`scrollback(n)`, colours too with `scrollback_styles(true)`",
    ]);
    let mut t = util::spawn_emit(
        Terminal::builder().size(20, 4),
        &["--seq", "1050", "DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(t.screen().scrollback_rows(), 1000);
    assert!(t.screen().scrollback_cell(0, 0).is_none());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(20, 4)
            .scrollback(10)
            .scrollback_styles(true)
            .timeout(Duration::from_secs(5)),
        &["--csi", "36m", "--seq", "20", "DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(t.screen().scrollback_rows(), 10);
    assert_eq!(
        t.screen().scrollback_cell(0, 0).map(|c| c.style().fg),
        Some(Color::Indexed(6))
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // What the budget does is in `graphics.rs`.
    page.row(&[
        "data of pictures (sixel, kitty)",
        "4 MiB",
        "`capture_graphics(bytes)`",
    ]);
    let kept = format!("capture_graphics: {},", 4 * 1024 * 1024);
    holds(Terminal::builder(), &kept);
    holds(
        Terminal::builder().capture_graphics(7),
        "capture_graphics: 7,",
    );

    // `cheatsheet_wait_frame_retains_last_eight_frames` counts them.
    page.row(&["complete frames for `wait_frame`", "the last 8", "fixed"]);

    page.end();
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn cheatsheet_wait_frame_retains_last_eight_frames() -> termlens::Result<()> {
    let mut steps: Vec<String> = Vec::new();
    for frame in 1..=10 {
        steps.push("--csi".into());
        steps.push("?2026h".into());
        steps.push("--csi".into());
        steps.push("H".into());
        steps.push(format!("frame-{frame:02}"));
        steps.push("--csi".into());
        steps.push("?2026l".into());
    }
    steps.push("--wait".into());

    let step_refs: Vec<&str> = steps.iter().map(String::as_str).collect();
    let mut t = util::emit(&step_refs)?;
    t.wait_until(|s| s.repaints() == 10)?;

    // Only the last 8 complete frames (03..=10) are retained for `wait_frame`.
    let first_kept = t.wait_frame(|_| true)?;
    assert!(
        first_kept.contains("frame-03"),
        "expected frame-03 to be the oldest of 8 retained frames:\n{first_kept}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
