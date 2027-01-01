//! Holds the newest tables of `docs/UPGRADING.md` to what termlens does
//! (#1030). Each row is named word for word, beside what its right half says.
//! The left half is the release before, which cannot be compiled here.

use std::time::Duration;

use termlens::{Error, GraphicsTransmission, Key, Screen, Terminal};

mod common;
use common::page::Table;

const PAGE: &str = "docs/UPGRADING.md";

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    let builder = Terminal::builder()
        .size(40, 6)
        .env_clear()
        .timeout(Duration::from_secs(30));
    common::spawn_emit(builder, steps)
}

/// A helper that ends in a wait and returns nothing, and the `match` and the
/// `map` of the page.
fn prompt(t: &mut Terminal) -> termlens::Result<()> {
    t.wait_until(|s| s.contains("ready")).map(drop)
}

fn arm(t: &mut Terminal) -> String {
    match t.wait_until(|s| s.contains("ready")) {
        Ok(_) => "drawn".into(),
        Err(error) => error.to_string(),
    }
}

/// Each pattern of the page, one an error matches and one it does not.
fn told(error: &Error) -> String {
    match error {
        Error::Timeout {
            waiting_for,
            timeout,
            screen,
            ..
        } => format!("{waiting_for} {timeout:?} {}", screen.size().0),
        Error::Eof { .. } | Error::Spawn { .. } | Error::Emulator { .. } | Error::Write { .. } => {
            "named".into()
        }
        Error::Input { message, .. } => message.clone(),
        Error::Parse { line, .. } => format!("line {line:?}"),
        Error::Size { .. } | Error::Pty { .. } => "no text".into(),
        _ => "another".into(),
    }
}

fn medium(transmission: GraphicsTransmission) -> &'static str {
    match transmission {
        GraphicsTransmission::Direct => "in the output itself",
        _ => "somewhere else",
    }
}

#[test]
fn what_the_compiler_shows() -> termlens::Result<()> {
    let mut page = Table::under(PAGE, "### The compiler shows these");

    let mut t = emit(&["ready", "--wait"])?;
    page.row(&[
        "`t.wait_until(a)` or `t.wait_idle(q)` is the last expression of a function that returns \
         `Result<()>`",
        "`t.wait_until(a).map(drop)`, or let the function return the `Screen`",
    ]);
    prompt(&mut t)?;
    page.row(&["`match t.wait_until(a) { Ok(()) => …`", "`Ok(_) => …`"]);
    assert_eq!(arm(&mut t), "drawn");
    page.row(&[
        "`t.wait_until(a).map(|()| t.screen())`",
        "`t.wait_until(a)`: it returns that screen",
    ]);
    let screen: Screen = t.wait_until(|s| s.contains("ready"))?;
    assert!(screen.contains("ready"), "{screen}");

    page.row(&[
        "`Error::Timeout { waiting_for, timeout, screen }` in a pattern",
        "`Error::Timeout { waiting_for, timeout, screen, .. }`",
    ]);
    let quick = Duration::from_millis(1);
    let timeout = t.wait_until_for(|_| false, quick).unwrap_err();
    assert!(told(&timeout).ends_with(" 1ms 40"), "{}", told(&timeout));
    page.row(&[
        "the same for `Eof`, `Spawn`, `Emulator` and `Write`",
        "add `..`",
    ]);
    let absent = Terminal::builder().spawn("/no/such/program").unwrap_err();
    assert_eq!(told(&absent), "named");
    page.row(&[
        "`Error::Size(_)`, `Error::Pty(_)`, `Error::Input(_)`, `Error::Parse(_)`",
        "`Error::Size { .. }`, and so on",
    ]);
    let narrow = Terminal::builder().size(1, 1).spawn("x").unwrap_err();
    assert_eq!(told(&narrow), "no text");
    page.row(&["`Error::Input(message)`", "`Error::Input { message, .. }`"]);
    let early = t.click(1, 1).unwrap_err();
    assert!(told(&early).contains("mouse tracking"), "{}", told(&early));
    page.row(&[
        "a test that builds an `Error` itself, other than `Error::Io`",
        "call something that fails that way",
    ]);
    assert_eq!(told(&std::io::Error::other("mine").into()), "another");
    page.row(&[
        "a `match` on `GraphicsTransmission` with all five variants",
        "add an arm `_ => …`",
    ]);
    assert_eq!(medium(GraphicsTransmission::File), "somewhere else");
    page.row(&[
        "Cargo warns that `[profile.dev.package.vt100]` in your `Cargo.toml` matches nothing",
        "Take its two lines out. Those for `termlens` are enough.",
    ]);
    let manifest = common::page::read("crates/termlens/Cargo.toml");
    let needs = manifest
        .split("\n[")
        .find(|part| part.starts_with("dependencies]"))
        .expect("the library depends on something");
    assert!(!needs.contains("vt100"), "{needs}");
    page.end();
    Ok(())
}

#[test]
fn what_a_run_shows() -> termlens::Result<()> {
    let mut page = Table::under(PAGE, "### A run shows these");

    page.row(&[
        "`t.send(key)?; t.wait_stable(q)?;` could return the screen from before the key",
        "It returns the answer to the key if that begins within `q`. A snapshot that was \
         recorded too early fails: look at the difference, then accept the new one.",
    ]);
    let quiet = Duration::from_millis(500);
    let mut t = emit(&["menu", "--wait", "--sleep", "50ms", "answer", "--wait"])?;
    t.wait_until(|s| s.contains("menu"))?;
    assert!(!t.wait_stable(quiet)?.contains("answer"));
    t.send(Key::Enter)?;
    let screen = t.wait_stable(quiet)?;
    assert!(screen.contains("answer"), "{screen}");
    page.row(&[
        "the same, with a program that can need longer than `q` for its answer",
        "Name what the answer shows: `t.snapshot_after(|s| s.contains(\"page 2\"))?`",
    ]);
    let mut t = emit(&["page 1", "--wait", "--sleep", "400ms", "page 2", "--wait"])?;
    t.wait_until(|s| s.contains("page 1"))?;
    t.send(Key::Enter)?;
    let screen = t.snapshot_after(|s| s.contains("page 2"))?;
    assert!(screen.contains("page 2"), "{screen}");

    page.row(&[
        "`t.wait_idle(q)?;` as a pause before the first input to a program that draws nothing, \
         such as `cat`",
        "It times out. Send at once: the terminal keeps the input until the program reads it.",
    ]);
    let mut t = emit(&["--wait", "read it", "--wait"])?;
    let short = Duration::from_millis(300);
    let error = t.wait_idle_for(Duration::from_millis(50), short);
    assert!(matches!(error, Err(Error::Timeout { .. })), "{error:?}");
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("read it"))?;

    page.row(&[
        "`s.contains(\"q\")` is true where the screen shows a `q` with a mark under it",
        "Write the whole character: `s.contains(\"q\\u{353}\")`.",
    ]);
    let s = Screen::parse("size: 8x2  cursor: 0,0\nq\u{353} ⚠\u{fe0f} Low\n")?;
    assert!(!s.contains("q") && s.contains("q\u{353}"), "{s}");
    page.row(&[
        "`s.contains(\"\\u{353}\")` looks for the mark alone",
        "`s.text().contains('\\u{353}')`",
    ]);
    assert!(!s.contains("\u{353}") && s.text().contains('\u{353}'));
    page.row(&[
        "`s.contains(\"⚠ Low\")` is false where the screen shows `⚠️ Low`",
        "It is true.",
    ]);
    assert!(s.contains("⚠ Low"), "{s}");
    page.row(&[
        "on Windows, `s.title()` is the path of the program until that sets a title",
        "It is empty until then. A screen saved as SVG or JSON held the path: look at the \
         difference, then accept the new one.",
    ]);
    assert_eq!(t.screen().title(), "");
    page.row(&[
        "on Windows, a program has the variables that stand in the registry, such as `PATH`, \
         whatever the test process has",
        "It has those of the test process, as on the other systems.",
    ]);
    page.row(&[
        "on Windows, `.spawn(\"myapp.exe\")` starts a file in the folder of the package",
        "`.spawn(\"./myapp.exe\")`: a name alone is looked for on `PATH`.",
    ]);
    page.row(&[
        "on Windows, a program that was started by a relative path shows that as its own name, \
         such as `usage: target/debug/myapp.exe`",
        "It shows the whole path. Look for the end of it, `myapp.exe`.",
    ]);
    page.row(&[
        r"on Windows, a program shows `\\?\C:\…` as its folder, because `current_dir` got a path from `std::fs::canonicalize`",
        r"It shows `C:\…`, as with `std::process::Command`. Take the `\\?\` off the path that the test looks for.",
    ]);
    // `the_variables_and_the_path_are_those_of_the_test_process`, in
    // `basic.rs`, has both, in a test process with variables of its own.
    page.row(&[
        "the line number is cut out of the text of `Error::Parse`",
        "`Error::Parse { line, .. }` has it, as an `Option<usize>`.",
    ]);
    let error = Screen::parse("size: 8x2  cursor: 0,0\na\n\nstyles:\n0: 0-3 pink\n").unwrap_err();
    assert_eq!(told(&error), "line Some(5)", "{error}");

    page.row(&[
        "`s.unsupported()` lists `^[[22;0;0t` and `^[[23;0;0t` after a curses program, such as \
         `less`",
        "They are not on the list, and `s.title()` is the title from before the program.",
    ]);
    let title = r"\e]0;shell\x07\e[22;0;0t\e]0;less\x07\e[23;0;0t";
    let mut t = emit(&["--raw", title, "done", "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    // ConPTY keeps a title of its own and passes on only its text.
    if !cfg!(windows) {
        assert_eq!(s.title(), "shell");
    }

    page.row(&[
        "`s.unsupported()` lists `^[[?7l` after a program such as `fzf`",
        "It is not on the list. What such a program writes past the edge is cut off there, and \
         does not go on in the next row.",
    ]);
    let long = format!(r"\e[?7l{:<40}!\e[?7h\r\ndone", "long");
    let mut t = emit(&["--raw", &long, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    // On Windows the console draws the row, and termlens what it makes of it.
    if !cfg!(windows) {
        assert_eq!(s.row_text(0), format!("{:<39}!", "long"));
        assert_eq!(s.find("done"), Some((1, 0)), "{s}");
    }

    page.row(&[
        "`s.unsupported()` lists `^[[s` and `^[[u`, `^[[?1048h` and `^[[?1048l`, or `^[[?1047h` \
         and `^[[?1047l`",
        "They are not on the list. The cursor goes back to where the program saved it, and the \
         last two go to the alternate screen and back.",
    ]);
    for (save, back) in [(r"\e[s", r"\e[u"), (r"\e[?1048h", r"\e[?1048l")] {
        let drawn = format!(r"one {save}\r\n\r\nthree{back}two\r\n\r\n\r\ndone");
        let mut t = emit(&["--raw", &drawn, "--wait"])?;
        let s = t.wait_until(|s| s.contains("done"))?;
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        // On Windows the console puts the cursor back, or knows no such mode.
        if !cfg!(windows) {
            assert_eq!(s.row_text(0).trim_end(), "one two", "{s}");
            assert_eq!(s.row_text(2).trim_end(), "three", "{s}");
        }
    }
    let up = r"shell\e[?1047h\e[H\e[2Jfull";
    let mut t = emit(&[
        "--raw",
        up,
        "--wait",
        "--raw",
        r"\e[?1047l\r\ndone",
        "--wait",
    ])?;
    let full = t.wait_until(|s| s.contains("full"))?;
    t.send(Key::Enter)?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    if !cfg!(windows) {
        assert!(full.alternate_screen() && !full.contains("shell"), "{full}");
        assert!(!s.alternate_screen() && s.contains("shell"), "{s}");
    }

    page.row(&[
        "`assert_eq!(s.unsupported(), [\"^[[59m\"]);` after a program made with `ratatui`",
        "`assert!(s.unsupported().is_empty());`",
    ]);
    let frame = r"\e[4munderlined\e[39m\e[49m\e[59m\e[0mdone";
    let mut t = emit(&["--raw", frame, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    page.row(&[
        "`s.unsupported()` lists `^[[?3;4l`, `^[[>4;0m`, `^[[<1u`, `^[]104` or another sequence \
         that only switches off what was never on, or a control character that does nothing, \
         such as `^@`",
        "They are not on the list.",
    ]);
    let quiet = r"\e[?3;4l\e[>4;0m\e[<1u\e]104\a\x00done";
    let mut t = emit(&["--raw", quiet, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());

    page.row(&[
        "a test looks for `waiting for the screen predicate to hold` in the text of an error",
        "Look for the beginning, `timed out after` or `terminal closed (EOF)`, which stays.",
    ]);
    let mut t = emit(&["bye"])?;
    for (error, begins) in [
        (
            emit(&["ready", "--wait"])?
                .wait_until_for(|_| false, short)
                .unwrap_err(),
            "timed out after",
        ),
        (
            t.wait_until(|_| false).unwrap_err(),
            "terminal closed (EOF)",
        ),
    ] {
        let text = error.to_string();
        assert!(
            text.starts_with(begins) && !text.contains("the screen predicate"),
            "{text}"
        );
    }

    page.row(&[
        "a test looks for `already exited` or `the child is gone` there",
        "Look for `has ended`: `the program has ended: exit code 0`.",
    ]);
    let mut t = emit(&["bye"])?;
    t.wait_exit()?;
    let says_so = |error: Error| {
        let text = error.to_string();
        assert!(
            text.contains("the program has ended: exit code 0"),
            "{text}"
        );
        assert!(
            !text.contains("already exited") && !text.contains("is gone"),
            "{text}"
        );
    };
    says_so(t.send(Key::Enter).unwrap_err());
    #[cfg(unix)]
    says_so(t.signal(termlens::Signal::Term).unwrap_err());

    page.row(&[
        "a test sends another key right behind an `Esc` that ends the program",
        "That key can be an error, `the program has ended`. Take it out, and wait for the end: \
         `t.wait_exit()?`.",
    ]);
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(30))
        .spawn(common::fixture_bin("form-echo"))?;
    t.wait_until(|s| s.contains("form-echo ready"))?;
    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    says_so(t.send(Key::Enter).unwrap_err());

    page.row(&[
        "a screen saved as SVG or HTML",
        "Its rows are lower, 16 px in an SVG where they were 18, so that the sides of a box have \
         no gaps. Accept the new one.",
    ]);
    let s = emit(&["bye"])?.screen();
    let height = format!("height=\"{}\"", 16 * s.rows());
    assert!(s.to_svg().contains(&height), "{}", s.to_svg());
    assert!(s.to_html().contains("line-height:1.14;"), "{}", s.to_html());

    page.row(&[
        "a snapshot of the `{:?}` of a `Screen`, as `insta::assert_debug_snapshot!` takes it",
        "The colours and styles of the screen are listed below its text. Look at the difference, \
         then accept the new one.",
    ]);
    let red = "size: 8x1  cursor: 0,0\nred\n\nstyles:\n0: 0-2 fg=1";
    let s = Screen::parse(&format!("{red}\n"))?;
    assert_eq!(format!("{s:?}"), format!("Screen(\n{red}\n)"));

    page.row(&[
        "a snapshot with styles, of a program that writes bold and dim at once, or a double or \
         curly underline",
        "The text is both bold and dim, and it is underlined. Look at the difference, then \
         accept the new one.",
    ]);
    let look = r"\e[1;2mboth\e[m \e[21mtwo\e[m \e[4:3mcurly\e[m done";
    let mut t = emit(&["--raw", look, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    // On Windows the console says what it has made of them.
    if !cfg!(windows) {
        let styles = s.with_styles().to_string();
        let expected = "0: 0-3 bold dim; 5-7 underline; 9-13 underline";
        assert!(styles.ends_with(expected), "{styles}");
    }

    page.row(&[
        "the same, of a program that draws in colour, such as over half of a wide character, \
         or past the end of the last row",
        "Blank cells have the colours of xterm in more places. Look at the difference, then \
         accept the new one.",
    ]);
    let look = r"\e[1;7m漢\e[m\e[44m\r\e[Cx\e[m done";
    let mut t = emit(&["--raw", look, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    // The half that is left is no longer bold and reverse. On Windows the
    // console draws the row again.
    if !cfg!(windows) {
        let styles = s.with_styles().to_string();
        assert!(styles.ends_with("\n0: 0-1 bg=4"), "{styles}");
    }
    // The row that scrolls in has the colour to its end.
    let look = r"\e[6;30H\e[31mred words that go on\e[m";
    let mut t = emit(&["--raw", look, "--wait"])?;
    let s = t.wait_until(|s| s.contains("go on"))?;
    if !cfg!(windows) {
        let styles = s.with_styles().to_string();
        assert!(styles.ends_with("\n5: 0-39 fg=1"), "{styles}");
    }

    page.row(&[
        "`s.logical_text()` cuts a wrapped line in two after a resize, or before a wide character",
        "It stays one line. What a narrower window has cut off is missing in it.",
    ]);
    let long = "a line that is too long for one row, so it goes on";
    for (line, width) in [
        (long.to_owned(), 44),
        (format!("{:<39}漢 done", "wide"), 40),
    ] {
        let mut t = emit(&[&line, "--wait"])?;
        t.wait_until(|s| s.contains(&line[line.len() - 4..]))?;
        t.resize(width, 6)?;
        let s = t.screen();
        // On Windows the console draws the rows again.
        if !cfg!(windows) {
            assert_eq!(s.logical_text().trim_end(), line, "{s}");
        }
    }
    let mut t = emit(&[
        "a line that is too long for one row, so it goes on",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("goes on"))?;
    t.resize(36, 6)?;
    if !cfg!(windows) {
        let line = t.screen().logical_text();
        assert_eq!(
            line.trim_end(),
            "a line that is too long for one row,it goes on"
        );
    }

    page.row(&[
        "`s.unsupported()` lists `^[[4:3m`, `^[[21m`, `^[[20h`, `^[[a`, `^[[e` or `^[#8`",
        "They are not on the list: termlens carries them out.",
    ]);
    let all = r"\e#8\e[2J\e[H\e[4:3ma\e[21mb\e[m\e[20h\e[a\e[e\e[20l done";
    let mut t = emit(&["--raw", all, "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    assert!(cfg!(windows) || s.unsupported().is_empty(), "{s}");

    page.row(&[
        "`s.unsupported()` is empty, though the program writes a sequence with a mistake in it, \
         such as `^[[2:3H` or `^[[48m`",
        "The sequence is on the list. Repair the program, or pin the entry.",
    ]);
    let mut t = emit(&["--raw", r"\e[2:3H\e[48m", "done", "--wait"])?;
    let s = t.wait_until(|s| s.contains("done"))?;
    // Windows' own console keeps such a sequence to itself.
    if !cfg!(windows) {
        assert_eq!(s.unsupported(), ["^[[2:3H", "^[[48m"]);
    }

    page.row(&[
        "a screen saved as JSON",
        "Most come out the same. `wrapped`, `unsupported`, `visual_bells` and the looks of the \
         cells can differ, for the reasons above. Look at the difference, then accept the new \
         one.",
    ]);
    // `tests/compat.rs` reads what each version has saved, and writes it again.
    page.end();
    Ok(())
}
