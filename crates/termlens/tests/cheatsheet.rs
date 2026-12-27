//! Exercises every table in `docs/CHEATSHEET.md` against the real harness so
//! the cheat sheet cannot drift from the implementation (#1022).

use std::time::Duration;

#[cfg(unix)]
use termlens::Scroll;
use termlens::{Color, Error, Key, Terminal};

mod common;
use common as util;

#[test]
fn cheatsheet_doc_and_links_exist() -> termlens::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cheatsheet = std::fs::read_to_string(root.join("docs/CHEATSHEET.md"))?;
    let readme = std::fs::read_to_string(root.join("README.md"))?;
    let skill = std::fs::read_to_string(root.join("skills/termlens/SKILL.md"))?;

    for heading in [
        "## Keys",
        "## Row or column first?",
        "## Colours in a saved screen",
        "## What the program sees of your environment",
        "## Limits, and how to change them",
    ] {
        assert!(
            cheatsheet.contains(heading),
            "docs/CHEATSHEET.md is missing {heading}"
        );
    }

    assert!(
        readme.contains("docs/CHEATSHEET.md"),
        "README.md should link docs/CHEATSHEET.md"
    );
    assert!(
        readme.contains("1,000 rows by default"),
        "README.md should state that 1,000 scrollback rows is a default"
    );
    assert!(
        skill.contains("docs/CHEATSHEET.md"),
        "skills/termlens/SKILL.md should link docs/CHEATSHEET.md"
    );
    Ok(())
}

#[test]
fn cheatsheet_keys_table() -> termlens::Result<()> {
    // Every key and modifier chord listed in the Keys table encodes cleanly.
    let single_keys = [
        Key::Char('j'),
        Key::Enter,
        Key::Esc,
        Key::Tab,
        Key::BackTab,
        Key::Backspace,
        Key::Delete,
        Key::Insert,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::F(5),
        Key::Ctrl('c'),
        Key::Alt('x'),
    ];
    for key in single_keys {
        assert!(!key.encode().is_empty(), "{key:?} encoded to empty bytes");
    }

    assert!(!Key::Right.ctrl().encode().is_empty());
    assert!(!Key::Up.shift().encode().is_empty());
    assert!(!Key::F(5).ctrl().shift().encode().is_empty());

    // `Key::Enter.alt()` compiles and panics, as the table warns.
    let panicked = std::panic::catch_unwind(|| Key::Enter.alt()).is_err();
    assert!(panicked, "expected Key::Enter.alt() to panic");

    // `send_str("Ada")` followed by `Key::Enter`, and `paste`.
    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Ada"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.paste("pasted")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("pasted"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // `send_after` sends a key after an explicit delay.
    let mut t = util::emit(&["ready", "NL", "--echo-line", "NL", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send_after(Duration::from_millis(50), Key::Char('j'))?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.row_text(1).contains('j'))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    Ok(())
}

#[cfg(unix)]
#[test]
fn cheatsheet_alt_enter_raw_bytes() -> termlens::Result<()> {
    let mut t = util::emit(&[
        "--raw-mode",
        "--no-icrnl",
        "ready",
        "NL",
        "--read-hex",
        "2",
        "NL",
        "--wait-for",
        "done",
    ])?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send_str("\x1b\r")?;
    t.wait_until(|s| s.contains("1b0d"))?;
    t.send_str("done\n")?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn cheatsheet_coordinates_table() -> termlens::Result<()> {
    // Place `X` at row 2, column 10 (1-based CSI 3;11H) in a 20x4 grid.
    let mut t = util::spawn_emit(
        Terminal::builder().size(20, 4),
        &["--csi", "3;11H", "X", "--wait"],
    )?;
    t.wait_until(|s| s.contains("X"))?;
    let screen = t.screen();

    // What you read: row first.
    assert_eq!(screen.find("X"), Some((2, 10)));
    assert_eq!(screen.cell(2, 10).map(|c| c.contents()), Some("X"));
    let (cursor_row, cursor_col, _) = screen.cursor();
    assert_eq!((cursor_row, cursor_col), (2, 11));

    // Sizes: column first.
    assert_eq!(screen.size(), (20, 4));
    t.resize(24, 6)?;
    t.wait_until(|s| s.size() == (24, 6))?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[cfg(unix)]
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
    // Emit indices 0..=7 (SGR 30..=37), 8..=15 (SGR 90..=97), and RGB #1e1e2e.
    let mut steps: Vec<String> = Vec::new();
    for code in 30..=37 {
        steps.push("--csi".into());
        steps.push(format!("{code}m"));
        steps.push("A".into());
    }
    for code in 90..=97 {
        steps.push("--csi".into());
        steps.push(format!("{code}m"));
        steps.push("B".into());
    }
    steps.push("--csi".into());
    steps.push("38;2;30;30;46m".into());
    steps.push("R".into());
    steps.push("--csi".into());
    steps.push("0m".into());
    steps.push("!".into());
    steps.push("--wait".into());

    let step_refs: Vec<&str> = steps.iter().map(String::as_str).collect();
    let mut t = util::emit(&step_refs)?;
    t.wait_until(|s| s.contains("!"))?;
    let screen = t.screen();

    for idx in 0u8..16 {
        let cell = screen.cell(0, u16::from(idx)).expect("colour cell exists");
        assert_eq!(
            cell.style().fg,
            Color::Indexed(idx),
            "column {idx} should have Color::Indexed({idx})"
        );
    }

    // Specific callouts from the prose below the colour table.
    assert_eq!(screen.cell(0, 6).unwrap().style().fg, Color::Indexed(6));
    assert_eq!(
        screen.cell(0, 16).unwrap().style().fg,
        Color::Rgb(0x1e, 0x1e, 0x2e)
    );
    let styled = screen.with_styles().to_string();
    assert!(styled.contains("fg=6"), "expected fg=6 in:\n{styled}");
    assert!(
        styled.contains("fg=#1e1e2e"),
        "expected fg=#1e1e2e in:\n{styled}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn cheatsheet_environment_table() -> termlens::Result<()> {
    // Default `Terminal::builder()`: TERM is xterm-256color, COLUMNS and LINES
    // are not inherited, PATH is inherited, `.env(...)` sets a variable.
    let mut t = util::spawn_emit(
        Terminal::builder().env("NO_COLOR", "1"),
        &[
            "TERM=",
            "--env",
            "TERM",
            "NL",
            "COLUMNS=",
            "--env",
            "COLUMNS",
            "NL",
            "LINES=",
            "--env",
            "LINES",
            "NL",
            "NO_COLOR=",
            "--env",
            "NO_COLOR",
            "NL",
            "PATH=",
            "--env",
            "PATH",
            "NL",
            "DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let screen = t.screen();
    let full = screen.full_text();
    assert!(full.contains("TERM=xterm-256color"), "{full}");
    assert!(full.contains("COLUMNS=unset"), "{full}");
    assert!(full.contains("LINES=unset"), "{full}");
    assert!(full.contains("NO_COLOR=1"), "{full}");
    assert!(!full.contains("PATH=unset"), "{full}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // `env_clear()` (also used by `termlens::bin!`): keeps TERM pinned, drops
    // PATH/HOME/COLUMNS/LINES, and pins SHELL to `/bin/sh` on Unix.
    let mut t = util::spawn_emit(
        Terminal::builder().env_clear().env("NO_COLOR", "1"),
        &[
            "TERM=",
            "--env",
            "TERM",
            "NL",
            "SHELL=",
            "--env",
            "SHELL",
            "NL",
            "COLUMNS=",
            "--env",
            "COLUMNS",
            "NL",
            "LINES=",
            "--env",
            "LINES",
            "NL",
            "PATH=",
            "--env",
            "PATH",
            "NL",
            "HOME=",
            "--env",
            "HOME",
            "NL",
            "NO_COLOR=",
            "--env",
            "NO_COLOR",
            "NL",
            "DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let screen = t.screen();
    assert!(screen.contains("TERM=xterm-256color"), "{screen}");
    #[cfg(unix)]
    assert!(screen.contains("SHELL=/bin/sh"), "{screen}");
    assert!(screen.contains("COLUMNS=unset"), "{screen}");
    assert!(screen.contains("LINES=unset"), "{screen}");
    assert!(screen.contains("PATH=unset"), "{screen}");
    assert!(screen.contains("HOME=unset"), "{screen}");
    assert!(screen.contains("NO_COLOR=1"), "{screen}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn cheatsheet_limits_and_defaults_table() -> termlens::Result<()> {
    // Size default is 80x24; 2..=1000 per axis is enforced.
    assert!(matches!(
        Terminal::builder()
            .size(1, 24)
            .spawn(util::fixture_bin("emit")),
        Err(Error::Size(_))
    ));
    assert!(matches!(
        Terminal::builder()
            .size(1001, 24)
            .spawn(util::fixture_bin("emit")),
        Err(Error::Size(_))
    ));

    let mut t = util::emit(&["ready", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    assert_eq!(t.screen().size(), (80, 24));

    // `wait_until_for` overrides the per-call deadline.
    let err = t.wait_until_for(|s| s.contains("never appears"), Duration::from_millis(40));
    assert!(matches!(err, Err(Error::Timeout { .. })));

    // `snapshot_after` and `wait_stable` return a settled `Screen`.
    let settled = t.snapshot_after(|s| s.contains("ready"))?;
    assert!(settled.contains("ready"));
    let stable = t.wait_stable(Duration::from_millis(30))?;
    assert!(stable.contains("ready"));

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // Scrollback defaults to 1,000 text-only rows; `scrollback(n)` and
    // `scrollback_styles(true)` change both.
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
            .capture_graphics(0)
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

    Ok(())
}

#[cfg(unix)]
#[test]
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
