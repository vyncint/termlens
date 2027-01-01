//! The CLI driven the way its users' programs are: through a PTY, by
//! termlens (#255). `diff` and `render` read the saved screens under
//! `tests/data`; `inspect` runs the `emit` fixture.

use termlens::{Color, Screen};

/// The helpers of the library's suite, for its `emit` fixture: the program
/// under inspection here, so that no test needs a shell (#979).
#[path = "../../termlens/tests/common/mod.rs"]
mod common;

/// The path of the `emit` fixture, built if need be.
fn emit() -> String {
    let path = common::fixture_bin("emit").into_os_string();
    path.into_string().expect("utf-8 path")
}

/// Whether `shown`, a directory as the inspected program printed it, is
/// `dir`. The two can be spelt differently: /tmp on macOS is a link to
/// /private/tmp, and Windows has a short and a verbatim form of a path.
fn same_directory(shown: &str, dir: &std::path::Path) -> bool {
    match (
        std::fs::canonicalize(shown.trim()),
        std::fs::canonicalize(dir),
    ) {
        (Ok(shown), Ok(dir)) => shown == dir,
        _ => false,
    }
}

fn data(name: &str) -> String {
    format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn diff_exits_one_and_paints_the_changed_cells_on_a_terminal() -> termlens::Result<()> {
    let mut t = termlens::bin!(
        "termlens",
        args(["diff", &data("before.snap"), &data("after.snap.new")])
    )?;
    let status = t.wait_exit()?;
    assert_eq!(status.code(), Some(1), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("size: 30x4"), "{s}");
    // Row 2 changed in one cell: `1` red on the left, `2` green on the right.
    let (row, col) = s.find("Counter: 1").expect("the before side");
    let one = s.cell(row, col + 9).unwrap();
    assert_eq!(one.contents(), "1");
    assert_eq!(one.style().fg, Color::Indexed(1), "{}", s.with_styles());
    let (row, col) = s.find("Counter: 2").expect("the after side");
    assert_eq!(s.cell(row, col + 9).unwrap().style().fg, Color::Indexed(2));
    // The style runs before → after, as the plain rendering prints them.
    assert!(
        s.contains("styles: 0: 0-4 fg=6 bold; 7-13 reverse → 0-4 fg=6 bold"),
        "{s}"
    );
    assert!(s.contains("2 rows unchanged"), "{s}");
    Ok(())
}

#[test]
fn diff_stays_plain_when_asked_and_exits_zero_on_the_same_picture() -> termlens::Result<()> {
    let mut t = termlens::bin!(
        "termlens",
        args([
            "diff",
            "--color",
            "never",
            &data("before.snap"),
            &data("after.snap.new")
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(1));
    let s = t.screen();
    assert!(
        s.contains("^"),
        "the marker line stands in for colour:\n{s}"
    );
    assert!(
        s.find_by(|c| c.style().fg != Color::Default).is_none(),
        "{}",
        s.with_styles()
    );

    let mut t = termlens::bin!(
        "termlens",
        args(["diff", &data("before.snap"), &data("before.snap")])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    assert!(t.screen().contains("no difference"), "{}", t.screen());
    Ok(())
}

/// A comparison of two differently sized screens says so in colour mode
/// too (#365): the plain rendering's second header line, the one naming
/// the overlap, used to be dropped by `colored()`'s prefix filter.
#[test]
fn diff_color_always_keeps_the_overlap_note_and_paints_the_rows() -> termlens::Result<()> {
    let mut t = termlens::bin!(
        "termlens",
        args([
            "diff",
            "--color",
            "always",
            &data("overlap-before.snap"),
            &data("overlap-after.snap")
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(1), "{}", t.screen());
    let s = t.screen();
    assert!(
        s.contains("compared over the 4x2 overlap; the rest is clipped"),
        "the note saying the comparison was partial:\n{s}"
    );
    // The rows are still painted: red for what the before screen showed,
    // green for what the after one shows.
    let (row, col) = s.find("abXX").expect("the after side");
    let two = s.cell(row, col + 2).expect("a changed cell");
    assert_eq!(two.contents(), "X");
    assert_eq!(two.style().fg, Color::Indexed(2), "{}", s.with_styles());
    // The before side's changed cells are two blanks here, and Windows' own
    // console does not carry a foreground-only run written around isolated
    // spaces across the line boundary: there the blanks arrive uncoloured
    // and the next row's red run is two cells wider (seen in the styles of
    // run 35188093990). The exact attribution is pinned where the stream
    // survives, and the note above is asserted everywhere.
    #[cfg(any(not(windows), newer_conpty))]
    {
        let (row, col) = s.find("│ab  │").expect("the before side");
        let blank = s.cell(row, col + 4).expect("a painted blank");
        assert_eq!(blank.style().fg, Color::Indexed(1), "{}", s.with_styles());
    }

    // An empty diff is still the one line, with no colour to go with it.
    let mut t = termlens::bin!(
        "termlens",
        args([
            "diff",
            "--color",
            "always",
            &data("overlap-before.snap"),
            &data("overlap-before.snap")
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    let s = t.screen();
    assert!(s.contains("no difference"), "{s}");
    assert!(
        s.find_by(|c| c.style().fg != Color::Default).is_none(),
        "{}",
        s.with_styles()
    );
    Ok(())
}

/// A diff across sizes prints each row clipped to the overlap, plain and
/// coloured, so every `│` sits in one column (#649). The wider side was
/// printed whole, past the note saying the rest is clipped, and the
/// coloured after side kept painted trailing blanks.
#[test]
fn diff_across_sizes_keeps_every_separator_in_one_column() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("termlens-clip-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let (big, small) = (dir.join("big.snap"), dir.join("small.snap"));
    std::fs::write(
        &big,
        "size: 30x3  cursor: 0,25\nhello world and more text\n",
    )
    .expect("write big");
    std::fs::write(&small, "size: 10x3  cursor: 0,5\njello\n\nlast  \n").expect("write small");
    // The text before each `│`, in columns: the rows here are ASCII, so a
    // column is a character once the SGR runs are taken out.
    let separators = |line: &str| -> Vec<usize> {
        let mut plain = String::new();
        let mut rest = line;
        while let Some(at) = rest.find('\x1b') {
            plain.push_str(&rest[..at]);
            let end = rest[at..].find('m').expect("an SGR run ends") + at + 1;
            rest = &rest[end..];
        }
        plain.push_str(rest);
        plain
            .match_indices('│')
            .map(|(at, _)| plain[..at].chars().count())
            .collect()
    };
    for (first, second) in [(&big, &small), (&small, &big)] {
        for color in ["never", "always"] {
            let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
                .args(["diff", "--color", color])
                .arg(first)
                .arg(second)
                .output()
                .expect("run termlens");
            assert_eq!(out.status.code(), Some(1));
            let printed = String::from_utf8(out.stdout).expect("UTF-8");
            let frames: Vec<Vec<usize>> = printed
                .lines()
                .filter(|l| l.contains('│'))
                .map(separators)
                .collect();
            assert!(!frames.is_empty(), "{printed}");
            assert!(
                frames.iter().all(|f| f == &[4, 15]),
                "--color {color}: the frames sit at {frames:?}:\n{printed}"
            );
            assert!(!printed.contains("more text"), "clipped:\n{printed}");
            // No painted blank trails a row: a coloured blank shows nothing.
            assert!(
                !printed.lines().any(|l| l.ends_with(" \x1b[0m")),
                "--color {color}: {printed:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A wide character stranded before other text — the shape 0.11.6 wrote,
/// in the corpus — is one column, and the coloured diff prints it as one
/// blank, as the plain one does (#781). It printed the glyph whole, two
/// columns, and the second `│` of the row stood a column right of every
/// other frame. The columns are counted on the terminal's terms: the
/// corpus row is ASCII and one CJK character.
#[test]
fn diff_color_keeps_a_stranded_wide_character_in_its_column() {
    use std::process::Command;
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../termlens/tests/compat/0.11.6/stranded-wide-redrawn.txt");
    let text = std::fs::read_to_string(&corpus).expect("the corpus file");
    let dir = std::env::temp_dir().join(format!("termlens-stranded-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let changed = dir.join("changed.txt");
    std::fs::write(&changed, text.replacen("abcd東Zyw", "abcd東Xyw", 1)).expect("write");
    let columns = |line: &str| -> Vec<usize> {
        let mut plain = String::new();
        let mut rest = line;
        while let Some(at) = rest.find('\x1b') {
            plain.push_str(&rest[..at]);
            let end = rest[at..].find('m').expect("an SGR run ends") + at + 1;
            rest = &rest[end..];
        }
        plain.push_str(rest);
        plain
            .match_indices('│')
            .map(|(at, _)| {
                plain[..at]
                    .chars()
                    .map(|ch| if ch.is_ascii() || ch == '│' { 1 } else { 2 })
                    .sum()
            })
            .collect()
    };
    for color in ["never", "always"] {
        let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(["diff", "--color", color])
            .arg(&corpus)
            .arg(&changed)
            .output()
            .expect("run termlens");
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let printed = String::from_utf8(out.stdout).expect("UTF-8");
        let row = printed
            .lines()
            .find(|line| line.starts_with("  0 │"))
            .expect("row 0 changed");
        assert_eq!(columns(row), [4, 13], "--color {color}:\n{printed}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A screen that a newer termlens saved can have an attribute that this one
/// does not know. The JSON reader skipped it, so `diff` said "no difference"
/// about two pictures that differ in it (#991). Now it is refused by name, as
/// the text format always did with an unknown token. A key outside the
/// picture, in `state` or at the top level, makes no difference.
#[test]
fn diff_refuses_an_attribute_it_does_not_know() {
    const KEY: &str = "unknown field `overline` (a newer termlens may have written this file), \
                       expected one of `";
    let saved = data("before.snap");
    let file = std::fs::read_to_string(&saved).expect("the saved screen");
    let text = &file[file.find("size: ").expect("its first line")..];
    let screen = Screen::parse(text).expect("a screen");
    let json = serde_json::to_string(&screen).expect("serialize");
    for (at, refused) in [
        (r#""style":{"#, true),
        (r#"[[{"#, true),
        (r#""state":{"#, false),
        ("{", false),
    ] {
        let newer = json.replacen(at, &format!(r#"{at}"overline":true,"#), 1);
        assert_ne!(newer, json, "{at}");
        let out = with_stdin(&["diff", &saved, "-"], &newer);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if refused {
            assert_eq!(out.status.code(), Some(2), "{at}: {out:?}");
            assert!(stderr.contains(KEY), "{at}: {stderr}");
        } else {
            assert_eq!(out.stdout, b"no difference\n", "{at}: {stderr}");
            assert_eq!(out.status.code(), Some(0), "{at}");
        }
    }

    let newer = text.replacen(" bold", " bold overline", 1);
    assert_ne!(newer, text);
    let out = with_stdin(&["diff", &saved, "-"], &newer);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        stderr.contains(
            "unknown style token \"overline\" (a newer termlens may have written this file)"
        ),
        "{stderr}"
    );
}

/// A text save and a JSON save of one screen are the same picture, a row
/// ending in a no-break space or an ideographic space included (#724). The
/// text form trims both with the padding and the JSON keeps them, so the
/// diff of the two exited 1 over a blank against a blank. The screen is the
/// one an `a`, a U+00A0, a new line and a U+3000 on a red background leave
/// on 6x2.
#[test]
fn diff_of_a_text_save_and_its_json_twin_is_empty_over_trailing_whitespace() {
    use std::process::Command;
    let screen = Screen::parse("size: 6x2  cursor: 1,2\na\u{a0}\n\u{3000}\n\nstyles:\n1: 0-1 bg=1")
        .expect("a 6x2 screen");
    assert!(screen.cell(1, 0).expect("the wide cell").is_wide());
    let text = screen.with_styles().to_string();
    assert_eq!(
        text, "size: 6x2  cursor: 1,2\na\n\n\nstyles:\n1: 0-1 bg=1",
        "the text keeps neither character"
    );
    let dir = std::env::temp_dir().join(format!("termlens-diff-twins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let (text_file, json_file) = (dir.join("screen.txt"), dir.join("screen.json"));
    std::fs::write(&text_file, text).expect("write the text save");
    let json = serde_json::to_string_pretty(&screen).expect("serialize");
    assert!(
        json.contains('\u{a0}') && json.contains('\u{3000}'),
        "{json}"
    );
    std::fs::write(&json_file, json).expect("write the JSON save");
    for (first, second) in [(&text_file, &json_file), (&json_file, &text_file)] {
        let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .arg("diff")
            .arg(first)
            .arg(second)
            .output()
            .expect("run termlens");
        let printed = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{printed}");
        assert_eq!(printed, "no difference\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two 1000x1000 screens that differ in every cell. Painting used to ask
/// the diff about each cell in turn, which took 8 s at 80,000 changed cells
/// and would not finish here (#595).
#[test]
fn diff_color_always_paints_a_full_screen_change_quickly() {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("termlens-big-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let screen = |ch: char| {
        let row = ch.to_string().repeat(1000);
        format!(
            "size: 1000x1000  cursor: 0,0\n{}\n",
            vec![row; 1000].join("\n")
        )
    };
    let (before, after, out) = (
        dir.join("before.snap"),
        dir.join("after.snap"),
        dir.join("out"),
    );
    std::fs::write(&before, screen('a')).expect("write before");
    std::fs::write(&after, screen('b')).expect("write after");

    // The output is tens of megabytes, so it goes to a file rather than a
    // pipe nobody drains while the test waits on the deadline.
    let mut child = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["diff", "--color", "always"])
        .arg(&before)
        .arg(&after)
        .stdout(std::fs::File::create(&out).expect("out file"))
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn termlens");
    // The exit is waited for on a thread of its own, so the deadline is a
    // bounded wait on the exit itself rather than a polling sleep
    // (CONTRIBUTING §3). On a regression the child is left to finish on its
    // own; the test has already failed by then.
    let (exited, exit) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = exited.send(child.wait());
    });
    let status = match exit.recv_timeout(Duration::from_secs(60)) {
        Ok(status) => status.expect("wait for termlens"),
        Err(_) => panic!("a coloured diff of two 1000x1000 screens took over 60 s"),
    };
    assert_eq!(status.code(), Some(1));
    let printed = std::fs::read_to_string(&out).expect("read output");
    assert!(
        printed.contains("\x1b[31ma\x1b[0m"),
        "the before side is painted red"
    );
    assert!(
        printed.contains("\x1b[32mb\x1b[0m"),
        "the after side is painted green"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--color` with no WHEN used to print the raw Option — `None` when the
/// flag ended the line, `Some("before.snap")` when it quietly ate the
/// operand after it — internals that name neither the flag's requirement
/// nor the mistake (#452).
#[test]
fn diff_names_a_missing_or_unknown_color_value() -> termlens::Result<()> {
    // The operand after the flag is taken as the value and refused as one
    // quoted word, exactly as `--color=pink` always was.
    let out = with_stdin(
        &[
            "diff",
            "--color",
            &data("before.snap"),
            &data("after.snap.new"),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The operand is the value, quoted and alone — `data()`'s absolute path
    // Debug-escapes its backslashes on Windows, so the shape is pinned at
    // the front and the eaten operand at the back, `Some(` nowhere.
    assert!(
        stderr.starts_with(r#"termlens: --color takes auto, always or never, got ""#)
            && stderr.contains("before.snap")
            && !stderr.contains("Some("),
        "the operand named as the value it was taken for: {stderr}"
    );

    // The flag ending the line has no value to quote, so it says it needs
    // one — the shape every other flag's missing argument takes.
    let out = with_stdin(
        &[
            "diff",
            &data("before.snap"),
            &data("after.snap.new"),
            "--color",
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--color needs a WHEN argument"),
        "the missing value, not `None`: {stderr}"
    );

    // The `=` spelling keeps its diagnostic, from the list it now shares.
    let out = with_stdin(
        &[
            "diff",
            "--color=pink",
            &data("before.snap"),
            &data("after.snap.new"),
        ],
        "",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(r#"--color takes auto, always or never, got "pink""#),
        "the offending word alone: {stderr}"
    );
    Ok(())
}

/// The three good WHENs, in both spellings of the flag (#452): `always`
/// paints even a pipe, `never` keeps it plain with the `^` marker line,
/// and `auto` is plain in a pipe — the same bytes as `never` there.
#[test]
fn diff_accepts_the_three_color_words_in_both_spellings() -> termlens::Result<()> {
    let before = data("before.snap");
    let after = data("after.snap.new");
    for word in ["auto", "always", "never"] {
        let inline = format!("--color={word}");
        // One flag, two spellings: `--color never` and `--color=never`
        // parse the same three words.
        for args in [
            vec!["diff", "--color", word, before.as_str(), after.as_str()],
            vec!["diff", inline.as_str(), before.as_str(), after.as_str()],
        ] {
            let out = with_stdin(&args, "");
            assert_eq!(out.status.code(), Some(1), "{word}: {out:?}");
            let stdout = String::from_utf8_lossy(&out.stdout);
            if word == "always" {
                assert!(stdout.contains('\x1b'), "painted: {stdout}");
            } else {
                assert!(stdout.contains('^'), "plain, marker line and all: {stdout}");
            }
        }
    }

    // In a pipe `auto` is `never`: same bytes, no escape to be found.
    let never = with_stdin(&["diff", "--color", "never", &before, &after], "");
    let auto = with_stdin(&["diff", "--color=auto", &before, &after], "");
    assert_eq!(never.stdout, auto.stdout, "a pipe is not a terminal");
    assert!(
        !auto.stdout.contains(&0x1b),
        "no ANSI in a pipe: {}",
        String::from_utf8_lossy(&auto.stdout)
    );
    Ok(())
}

#[test]
fn render_writes_svg_html_ansi_and_text() -> termlens::Result<()> {
    for (flag, needle) in [("--svg", "<svg"), ("--html", "<pre"), ("--text", "styles:")] {
        let mut t = termlens::bin!("termlens", args(["render", flag, &data("before.snap")]))?;
        assert_eq!(t.wait_exit()?.code(), Some(0), "{flag}: {}", t.screen());
        assert!(t.screen().contains(needle), "{flag}:\n{}", t.screen());
    }
    // ANSI is the screen itself, styles and all, painted into our PTY.
    let mut t = termlens::bin!("termlens", args(["render", "--ansi", &data("before.snap")]))?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    let s = t.screen();
    let (row, col) = s.find("myapp").expect("the title");
    let title = s.cell(row, col).unwrap().style();
    assert!(
        title.bold && title.fg == Color::Indexed(6),
        "{}",
        s.with_styles()
    );
    let (row, col) = s.find("secret").expect("the field");
    assert!(
        s.cell(row, col).unwrap().style().conceal,
        "{}",
        s.with_styles()
    );
    Ok(())
}

/// `render --json` writes what `render --text` reads (#373): the format-1
/// JSON document `docs/STABILITY.md` promises. The CLI could read the
/// format and not write it, so the two promised saved-screen formats
/// converted in one direction only.
#[test]
fn render_json_writes_the_document_render_text_reads_back() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");

    let json = Command::new(bin)
        .args(["render", "--json", &data("before.snap")])
        .output()?;
    assert_eq!(json.status.code(), Some(0), "{json:?}");
    let document = String::from_utf8(json.stdout).expect("utf-8 JSON");
    let value: serde_json::Value = serde_json::from_str(&document).expect("a JSON document");
    assert_eq!(value["format"], 1, "{document}");
    // The library reads its own document back, byte for byte.
    let screen: Screen = serde_json::from_str(&document).expect("a termlens Screen");
    assert_eq!(screen.size(), (30, 4));
    assert_eq!(
        document,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&screen).expect("serialize")
        )
    );

    // text -> json -> text: the round trip through the two formats lands on
    // the bytes the text rendering prints.
    let from_text = Command::new(bin)
        .args(["render", "--text", &data("before.snap")])
        .output()?;
    assert_eq!(from_text.status.code(), Some(0), "{from_text:?}");
    let back = with_stdin(&["render", "--text", "-"], &document);
    assert_eq!(back.status.code(), Some(0), "{back:?}");
    assert_eq!(
        back.stdout, from_text.stdout,
        "json -> text is the same screen"
    );

    // --out carries exactly the bytes stdout did, and stdin is an input
    // like any path: `render --json -` is `render --json before.snap`.
    let dir = std::env::temp_dir().join(format!("termlens-render-json-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let written = dir.join("screen.json");
    let out = Command::new(bin)
        .args([
            "render",
            "--json",
            "--out",
            written.to_str().expect("utf-8 path"),
            &data("before.snap"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.is_empty(), "--out means not stdout: {out:?}");
    assert_eq!(std::fs::read(&written)?, document.as_bytes());
    let piped = with_stdin(&["render", "--json", "-"], &document);
    assert_eq!(piped.status.code(), Some(0), "{piped:?}");
    assert_eq!(piped.stdout, document.as_bytes(), "stdin is a path's equal");

    // A JSON file renders through --json unchanged — format 1 in, the same
    // document out.
    let again = Command::new(bin)
        .args(["render", "--json", written.to_str().expect("utf-8 path")])
        .output()?;
    assert_eq!(again.status.code(), Some(0), "{again:?}");
    assert_eq!(
        again.stdout,
        document.as_bytes(),
        "the JSON twin round-trips through the CLI"
    );

    let help = Command::new(bin).args(["render", "--help"]).output()?;
    let usage = String::from_utf8_lossy(&help.stdout);
    let line = usage.lines().find(|line| line.starts_with("Usage: "));
    let line = line.expect("a usage line");
    assert!(
        line.contains("--json"),
        "the usage line lists --json: {line}"
    );

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A window title can hold DEL and the characters from U+0080 to U+009F, and a
/// terminal that shows the JSON could act on them. They are written out, as
/// those below U+0020 are, and read back as they were.
#[test]
fn render_json_writes_every_control_character_out() {
    let screen = Screen::parse("size: 4x1  cursor: hidden\n\u{a0}é\u{bf}漢\n").expect("a screen");
    let mut saved = serde_json::to_value(&screen).expect("serialize");
    let title = "\u{1b}a\u{7f}\u{80}b\u{9b}\u{9f}\u{a0}é\u{bf}";
    saved["state"]["title"] = title.into();
    let out = with_stdin(&["render", "--json", "-"], saved.to_string());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let document = String::from_utf8(out.stdout).expect("utf-8 JSON");
    let written = "\"title\": \"\\u001ba\\u007f\\u0080b\\u009b\\u009f\u{a0}é\u{bf}\"";
    assert!(document.contains(written), "{document}");
    assert!(
        !document.contains(|c: char| c.is_control() && c != '\n'),
        "{document:?}"
    );
    let back: Screen = serde_json::from_str(&document).expect("a termlens Screen");
    assert_eq!(back.title(), title);
    assert_eq!(back.text(), screen.text());
}

/// JSON permits leading spaces, tabs and CRs as well as newlines (#786).
/// Saved screens must render identically from a file and from stdin.
#[test]
fn render_accepts_json_with_leading_whitespace() -> termlens::Result<()> {
    use std::process::Command;
    let saved = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--json", &data("before.snap")])
        .output()?;
    assert!(saved.status.success(), "{saved:?}");
    let json = String::from_utf8(saved.stdout).expect("UTF-8 JSON");
    let expected = with_stdin(&["render", "--text", "-"], &json);
    assert!(expected.status.success(), "{expected:?}");

    let path = std::env::temp_dir().join(format!(
        "termlens-leading-json-whitespace-{}.json",
        std::process::id()
    ));
    let mut failures = Vec::new();
    for prefix in [" ", "\t", "\r", "\n", " \t\r\n"] {
        let document = format!("{prefix}{json}");
        std::fs::write(&path, &document)?;
        let file = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text"])
            .arg(&path)
            .output()?;
        let stdin = with_stdin(&["render", "--text", "-"], &document);
        for (source, out) in [("file", file), ("stdin", stdin)] {
            if !out.status.success() || out.stdout != expected.stdout {
                failures.push(format!("{source}, prefix {prefix:?}: {out:?}"));
            }
        }
    }
    let _ = std::fs::remove_file(&path);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

/// Format detection may look past Unicode whitespace, but JSON's parser
/// must still reject whitespace outside the JSON grammar.
#[test]
fn render_does_not_accept_non_json_whitespace() {
    let screen = Screen::parse("size: 1x1  cursor: 0,0\nx").expect("the saved screen");
    let json = serde_json::to_string(&screen).expect("serialize");
    for prefix in ["\u{a0}", "\u{b}"] {
        let out = with_stdin(&["render", "--text", "-"], format!("{prefix}{json}"));
        assert_eq!(out.status.code(), Some(2), "{prefix:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{prefix:?}: {out:?}");
    }
}

#[test]
fn a_file_that_is_not_a_screen_exits_two_and_names_it() -> termlens::Result<()> {
    // Wide, so the path in the diagnostic is not wrapped across two rows.
    let mut t = termlens::bin!(
        "termlens",
        size(200, 10),
        args(["render", "--svg", &data("missing.snap")])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    assert!(
        t.screen().contains("termlens: ") && t.screen().contains("missing.snap"),
        "{}",
        t.screen()
    );

    let mut t = termlens::bin!(
        "termlens",
        args(["diff", &data("cli.rs"), &data("before.snap")])
    )?;
    // tests/data/cli.rs does not exist either; the source file next door is
    // the one that parses to nothing.
    assert_eq!(t.wait_exit()?.code(), Some(2));

    let mut t = termlens::bin!("termlens", args(["frobnicate"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    assert!(t.screen().contains("unknown command"), "{}", t.screen());
    Ok(())
}

/// A screen that does not parse is refused with the line of the file it
/// fails on, whatever comes before the screen (#941). An insta header and
/// blank lines were dropped before the count, so for an insta snapshot the
/// number was too small by the length of its header, and the line it named
/// was one that reads.
#[test]
fn a_parse_error_names_the_line_of_the_file() {
    let text = "size: 8x2  cursor: 0,0\nhi\n\n\nstyles:\n1: 0 wobble\n";
    let json = "{\n  \"size\": 1,\n  \"cols\": \"eight\"\n}\n";
    let header = "---\nsource: tests/ui.rs\nexpression: screen\n---\n";
    // Past the bytes that are read to tell JSON from the text format.
    let far = "\n".repeat(70_000);
    for (above, lines) in [
        ("", 0),
        (header, 4),
        // As insta writes it with `omit_expression`.
        ("---\nsource: tests/ui.rs\n---\n", 3),
        (&format!("{header}\n\n"), 6),
        ("\n\n", 2),
        (&format!("\u{feff}{header}"), 4),
        (&far, 70_000),
    ] {
        let shown = above.get(..60).unwrap_or(above);
        for (screen, message) in [
            (
                text,
                format!("saved screen: line {}: unknown style token", lines + 6),
            ),
            // The `size:` line itself.
            (
                "size 8x2\n",
                format!("saved screen: line {}: expected `size: ", lines + 1),
            ),
            (json, format!(" at line {} column ", lines + 3)),
        ] {
            for newline in ["\n", "\r\n"] {
                let file = format!("{above}{screen}").replace('\n', newline);
                for args in [
                    &["render", "--text", "-"][..],
                    &["diff", &data("before.snap"), "-"],
                ] {
                    let out = with_stdin(args, &file);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    assert_eq!(out.status.code(), Some(2), "{shown:?}: {stderr}");
                    assert!(
                        stderr.contains(&message),
                        "{shown:?}: {message:?}, got {stderr}"
                    );
                }
            }
        }
    }

    // No screen at all has no line to name.
    let out = with_stdin(&["render", "--text", "-"], header);
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "termlens: <stdin>: could not parse a saved screen: \
         empty input; expected a `size: …` header\n"
    );
}

/// A flag typed in place of a subcommand is an unknown option, not an
/// unknown command (#475). `-v` and `--verbose` are the two most likely
/// wrong guesses at this CLI, and both are flags. `nonesuch` stays a
/// command — `check-cli-contract.sh` pins the exit, this pins the word —
/// and so does a bare `-`, which every subcommand reads as standard input
/// rather than as an option.
#[test]
fn a_top_level_flag_is_an_unknown_option_not_a_command() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    for flag in ["--verbose", "-v"] {
        let out = Command::new(bin).arg(flag).output().expect("spawn");
        assert_eq!(out.status.code(), Some(2), "{flag}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr,
            format!("termlens: unknown option {flag:?} (try --help)\n"),
            "{flag}"
        );
    }

    for command in ["nonesuch", "-"] {
        let out = Command::new(bin).arg(command).output().expect("spawn");
        assert_eq!(out.status.code(), Some(2), "{command}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("termlens: unknown command {command:?} (try --help)\n"),
            "{command}"
        );
    }
}

#[test]
fn the_text_a_wait_error_prints_is_a_saved_screen_too() -> termlens::Result<()> {
    // No header, no styles block: the block from a CI log.
    let path = std::env::temp_dir().join(format!("termlens-cli-{}.txt", std::process::id()));
    std::fs::write(&path, "size: 10x2  cursor: hidden\nhello\n")?;
    let mut t = termlens::bin!(
        "termlens",
        args(["render", "--text", path.to_str().unwrap()])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(
        s.contains("size: 10x2  cursor: hidden") && s.contains("(none)"),
        "{s}"
    );
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[test]
fn a_crlf_checkout_of_a_snap_still_parses() -> termlens::Result<()> {
    // Git on Windows may hand the file over with CRLF endings; the header
    // and the grid are line-based and must not care.
    // (Normalized first: on Windows the checkout may already be CRLF.)
    let crlf = std::fs::read_to_string(data("before.snap"))?
        .replace("\r\n", "\n")
        .replace('\n', "\r\n");
    let path = std::env::temp_dir().join(format!("termlens-cli-crlf-{}.snap", std::process::id()));
    std::fs::write(&path, crlf)?;
    let mut t = termlens::bin!(
        "termlens",
        args(["render", "--text", path.to_str().unwrap()])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    assert!(t.screen().contains("myapp  > Alpha"), "{}", t.screen());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// A saved screen that a Windows shell wrote still reads (#716). Windows
/// PowerShell 5.1's `>` re-encodes a program's output as UTF-16LE behind a
/// byte-order mark, with CRLF line endings, and `Out-File -Encoding utf8`
/// puts a UTF-8 mark in front. `render` and `diff` refused each of them, and
/// reported marked JSON as a text snapshot with a bad header. Every one now
/// reads as the screen it was saved from, as a file and on a pipe; the
/// screen has an insta header, two wide characters and a styles block.
#[test]
fn render_and_diff_read_a_screen_behind_a_byte_order_mark() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-bom-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let before = data("before.snap");
    let run = |args: &[&str]| {
        Command::new(bin)
            .args(args)
            .output()
            .expect("termlens runs")
    };
    let expected = run(&["render", "--text", &before]);
    assert_eq!(expected.status.code(), Some(0), "{expected:?}");
    // (Normalized first: on Windows the checkout may already be CRLF.)
    let text = std::fs::read_to_string(&before)
        .unwrap()
        .replace("\r\n", "\n");
    let json = String::from_utf8(run(&["render", "--json", &before]).stdout).unwrap();

    let marked = |text: &str| [&[0xef, 0xbb, 0xbf], text.as_bytes()].concat();
    // What PowerShell's `>` writes: the mark, CRLF, two bytes a unit.
    let utf16 = |text: &str, big_endian: bool| -> Vec<u8> {
        std::iter::once(0xfeff)
            .chain(text.replace('\n', "\r\n").encode_utf16())
            .flat_map(|unit| {
                if big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            })
            .collect()
    };
    for (name, bytes) in [
        ("utf8-mark.snap", marked(&text)),
        ("utf8-mark.json", marked(&json)),
        ("utf16le.snap", utf16(&text, false)),
        ("utf16be.snap", utf16(&text, true)),
        ("utf16le.json", utf16(&json, false)),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).expect("the file is written");
        let path = path.to_str().unwrap();

        let rendered = run(&["render", "--text", path]);
        assert_eq!(rendered.status.code(), Some(0), "{name}: {rendered:?}");
        assert_eq!(rendered.stdout, expected.stdout, "{name}");
        let piped = with_stdin(&["render", "--text", "-"], &bytes);
        assert_eq!(piped.status.code(), Some(0), "{name} on a pipe: {piped:?}");
        assert_eq!(piped.stdout, expected.stdout, "{name} on a pipe");

        for args in [["diff", &before, path], ["diff", path, &before]] {
            let same = run(&args);
            assert_eq!(same.status.code(), Some(0), "{args:?}: {same:?}");
            assert_eq!(same.stdout, b"no difference\n", "{args:?}");
        }
    }

    // Behind a UTF-16 mark the bytes are UTF-16 or nothing: half a code unit
    // and a surrogate without its pair are refused, and named as what they
    // are rather than as bad UTF-8.
    for (name, tail) in [
        ("odd.snap", &b"s\0i"[..]),
        ("lone.snap", &[0x3d, 0xd8, b'!', 0][..]),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, [&[0xff, 0xfe], tail].concat()).expect("the file is written");
        let path = path.to_str().unwrap();
        let out = run(&["render", "--text", path]);
        assert_eq!(out.status.code(), Some(2), "{name}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("termlens: {path}: stream did not contain valid UTF-16\n"),
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A screen saved as UTF-32 — what PowerShell's `Out-File -Encoding utf32`
/// writes, behind the mark `FF FE 00 00` or `00 00 FE FF` — is refused by
/// name, in either byte order, as a file and on a pipe, text or JSON
/// (#784). Little-endian's mark begins with UTF-16LE's, so it was decoded
/// as UTF-16 and refused with a header error full of NULs; big-endian's
/// was "not valid UTF-8": two byte orders of one encoding, two unrelated
/// diagnoses.
#[test]
fn render_refuses_utf32_by_name() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("termlens-utf32-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let text = "size: 10x2  cursor: 0,2\nhi\n\nstyles:\n0: 0-1 bold\n";
    let json = String::from_utf8(with_stdin(&["render", "--json", "-"], text).stdout).unwrap();
    for (name, big_endian, content) in [
        ("le.snap", false, text),
        ("be.snap", true, text),
        ("le.json", false, json.as_str()),
        ("be.json", true, json.as_str()),
    ] {
        let bytes: Vec<u8> = std::iter::once('\u{feff}')
            .chain(content.chars())
            .flat_map(|ch| {
                let unit = u32::from(ch);
                if big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            })
            .collect();
        let path = dir.join(name);
        std::fs::write(&path, &bytes).expect("the file is written");
        let path = path.to_str().unwrap();
        let file = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", path])
            .output()
            .expect("termlens runs");
        let piped = with_stdin(&["render", "--text", "-"], &bytes);
        for (source, out, shown) in [("file", file, path), ("pipe", piped, "<stdin>")] {
            assert_eq!(
                out.status.code(),
                Some(2),
                "{name} from a {source}: {out:?}"
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                format!(
                    "termlens: {shown}: the byte-order mark says UTF-32, which termlens \
                     does not read (it reads UTF-8 and UTF-16)\n"
                ),
                "{name} from a {source}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A JSON screen that is not UTF-8 is refused in the words 0.11.10 used and
/// the text format still uses, "stream did not contain valid UTF-8", by
/// `render` and `diff`, as a file and on a pipe. What Windows PowerShell's
/// `Set-Content` writes is the ANSI code page: an `é` in a title is the
/// one byte `E9`. Once JSON streamed (#777), serde_json met that byte
/// before anything checked the input, and the refusal read "not a termlens
/// Screen: invalid unicode code point at line 83 column 18" here, or
/// "trailing characters" for a byte after the document.
#[test]
fn render_and_diff_refuse_json_that_is_not_utf8_in_the_old_words() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("termlens-latin1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let before = data("before.snap");
    let json = String::from_utf8(
        with_stdin(&["render", "--json", "-"], "size: 4x1  cursor: 0,0\nhi").stdout,
    )
    .unwrap()
    .replacen("\"title\": \"\"", "\"title\": \"caf\u{e9}\"", 1);
    // The é as Set-Content writes it, inside the document, and after it.
    let mut inside = json.clone().into_bytes();
    let at = inside
        .windows(2)
        .position(|w| w == "\u{e9}".as_bytes())
        .expect("the é is written");
    inside.splice(at..at + 2, [0xe9]);
    let mut after = json.into_bytes();
    after.extend_from_slice(b"\xe9\n");
    for (name, bytes) in [("inside.json", inside), ("after.json", after)] {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).expect("the file is written");
        let path = path.to_str().unwrap();
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_termlens"))
                .args(args)
                .output()
                .expect("termlens runs")
        };
        for (what, out, shown) in [
            ("render", run(&["render", "--text", path]), path),
            ("diff", run(&["diff", path, &before]), path),
            (
                "render on a pipe",
                with_stdin(&["render", "--text", "-"], &bytes),
                "<stdin>",
            ),
        ] {
            assert_eq!(out.status.code(), Some(2), "{name}, {what}: {out:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                format!("termlens: {shown}: stream did not contain valid UTF-8\n"),
                "{name}, {what}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inspect_prints_the_screen_and_the_exit_trailer() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        args(["inspect", "--size", "20x3", &emit, "hi there"])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("size: 20x3") && s.contains("hi there"), "{s}");
    assert!(s.contains("--- exited: exit code 0 ---"), "{s}");

    let mut t = termlens::bin!("termlens", args(["inspect", "--size", "12", "sh"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    assert!(
        t.screen().contains("expected e.g. 120x40"),
        "{}",
        t.screen()
    );

    // The `=` spelling reaches the same parse, so it keeps the same
    // diagnostic, naming the flag the user typed and not the whole token.
    let mut t = termlens::bin!("termlens", args(["inspect", "--size=12", "sh"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    assert!(
        t.screen()
            .contains("bad --size \"12\", expected e.g. 120x40"),
        "{}",
        t.screen()
    );
    Ok(())
}

/// A command line in quotes is one word, and no program has that name (#1024).
#[test]
fn inspect_asks_about_a_quoted_command_line() -> termlens::Result<()> {
    // The hint is given when the first word is a program on PATH.
    let emit = common::fixture_bin("emit");
    let path = emit.parent().expect("a directory");
    let path = path.to_str().expect("utf-8 path");
    // On Windows the PTY layer took `emit.exe --exit 0` for `emit.exe`.
    let quoted = format!("emit{} --exit 0", std::env::consts::EXE_SUFFIX);
    let mut t = termlens::bin!(
        "termlens",
        size(200, 12),
        env("PATH", path),
        args(["inspect", &quoted])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(2), "{}", t.screen());
    let hint = format!("did you mean `termlens inspect {quoted}`, without the quotes?");
    assert!(t.screen().contains(&hint), "{}", t.screen());

    // No program is called `no-such-program` either, so there is no hint.
    let mut t = termlens::bin!(
        "termlens",
        size(200, 12),
        env("PATH", path),
        args(["inspect", "no-such-program here"])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(2), "{}", t.screen());
    assert!(!t.screen().contains("did you mean"), "{}", t.screen());
    Ok(())
}

/// What `termlens inspect` does with `args`, in pipes: the exit code, the
/// standard output and the standard error.
fn inspected(args: &[&str]) -> (Option<i32>, String, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["inspect", "--size", "40x6"])
        .args(args)
        .output()
        .expect("termlens runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `--wait`, `--press` and `--type` are done in the order in which they are
/// written, and the screen after the last of them is printed (#1034).
#[test]
fn inspect_reaches_a_screen_behind_a_key() {
    let emit = emit();
    // `Hello` comes only after a line that is `Ada` and nothing else.
    let program = [&*emit, "Name? ", "--wait-for", "Ada", "Hello", "--wait"];
    // Enter waits for the echo: Windows' own console can keep the last of
    // several inputs in a row back until more is typed (#978).
    let steps = [
        "--wait", "Name?", "--type", "Ada", "--wait", "Ada", "--press", "Enter",
    ];
    let (code, out, err) = inspected(&[&steps[..], &program].concat());
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(
        out.contains("\nHello"),
        "the screen after Enter: {out}{err}"
    );
    let steps = [
        "--wait=Name?",
        "--type=Ada",
        "--wait=Ada",
        "--press=enter",
        "--wait=Hello",
    ];
    let (code, out, err) = inspected(&[&steps[..], &program].concat());
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("\nHello"), "{out}{err}");
    // Another order is another input.
    let steps = ["--wait", "Name?", "--press", "Enter", "--type", "Ada"];
    let (code, out, err) = inspected(&[&steps[..], &program].concat());
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(!out.contains("Hello"), "Enter came first: {out}{err}");
}

/// The first key waits until the program has drawn its screen: one that comes
/// before the program has set up its terminal arrives as another key, or not
/// at all. And the screen that is printed is the one after the key, although
/// the one before it has been quiet for long enough (#1034).
#[test]
fn inspect_presses_a_key_once_the_program_is_ready_for_it() {
    let form = common::fixture_bin("form-echo").into_os_string();
    let form = form.into_string().expect("utf-8 path");
    for (steps, last) in [
        (&["--press", "Enter"][..], "last: enter"),
        (&["--type", "abc"], "input: abc"),
        (&["--press", "Ctrl-Right"], "last: ctrl+right"),
        (&["--press", "x", "--press", "Backspace"], "last: backspace"),
    ] {
        let (code, out, err) = inspected(&[steps, &[&*form]].concat());
        assert_eq!(code, Some(0), "{steps:?}: {out}{err}");
        assert!(out.contains(last), "{steps:?}, not {last:?}: {out}{err}");
    }
}

/// After the last key the program has `--idle` to begin its answer, and the
/// answer may come in pieces. The screen was quiet for long enough before the
/// key, and that says nothing about the time after it (#1034).
#[test]
fn inspect_waits_for_the_whole_answer_to_the_last_key() {
    let emit = emit();
    // Raw mode, or the terminal's echo of the Enter would restart the clock.
    let mut program = vec![&*emit, "--raw-mode", "Go? ", "--wait"];
    for piece in ["one ", "two ", "three ", "four"] {
        program.extend(["--sleep", "200ms", piece]);
    }
    program.push("--wait");
    let steps = ["--idle", "1000", "--press", "Enter"];
    let (code, out, err) = inspected(&[&steps[..], &program].concat());
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("one two three four"), "{out}{err}");
}

/// Esc with a key behind it is how a terminal writes Alt and that key, so
/// `--press Esc --press x` has to leave a gap. The form ends at an Esc.
#[cfg(unix)]
#[test]
fn inspect_keeps_an_esc_and_the_next_key_apart() {
    let form = common::fixture_bin("form-echo").into_os_string();
    let form = form.into_string().expect("utf-8 path");
    let (code, out, err) = inspected(&["--press", "Esc", "--press", "x", &form]);
    assert!(!out.contains("alt:x"), "{out}{err}");
    assert_eq!(code, Some(1), "nobody is there for the `x`: {out}{err}");
    // Without a place in the source of this program, which would say nothing
    // to who runs it (#996).
    let why = format!(
        "termlens: --press x: failed to send Char('x') to `{form}`: \
         the program has ended: exit code 0\n--- screen at the failed write ---\n"
    );
    assert!(err.starts_with(&why), "{err}");
    assert!(err.contains("--- exited: exit code 0 ---"), "{err}");
}

/// Some programs themselves wait for more after an Esc, those made with Node.js
/// for half a second. Who calls `inspect` cannot say how long to wait.
#[test]
fn inspect_leaves_an_esc_alone_for_longer_than_half_a_second() {
    let emit = emit();
    // Nothing else here takes half a second: no quiet time is waited for, and the
    // program ends by itself.
    let program = [&*emit, "--raw-mode", "Go? ", "--read", "2"];
    let first = ["--idle", "1", "--wait", "Go?"];
    let keys = ["--press", "Esc", "--press", "x", "--wait", "Ex"];
    let begun = std::time::Instant::now();
    let (code, out, err) = inspected(&[&first[..], &keys, &program].concat());
    let took = begun.elapsed();
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("Go? Ex"), "{out}{err}");
    assert!(took > std::time::Duration::from_millis(550), "{took:?}");
}

/// A text that does not come: exit code 1, nothing on standard output, where
/// it would be saved as the screen that was asked for, and on standard error
/// the message with the screen under it, once (#1034).
#[test]
fn inspect_says_which_text_did_not_come() {
    let emit = emit();
    let args = ["--timeout", "1", "--wait", "Goodbye", &emit, "Hi", "--wait"];
    let (code, out, err) = inspected(&args);
    assert_eq!((code, &*out), (Some(1), ""), "{err}");
    assert_eq!(
        err.replace("\r\n", "\n"),
        "termlens: --wait \"Goodbye\": the text did not appear within 1s\n\
         --- screen at timeout ---\n\
         size: 40x6  cursor: 0,2\n\
         Hi\n\n\n\n\n\n\
         --- still running (killed on exit) ---\n"
    );
}

/// The same when the program ends before the text comes, with how it ended.
/// On Windows nothing says that a program has closed its terminal, so there
/// the wait goes on to its end.
#[cfg(unix)]
#[test]
fn inspect_says_that_the_program_ended_before_the_text_came() {
    let emit = emit();
    let (code, out, err) = inspected(&["--wait", "Goodbye", &emit, "Hi", "--exit", "3"]);
    assert_eq!((code, &*out), (Some(1), ""), "{err}");
    assert_eq!(
        err,
        "termlens: --wait \"Goodbye\": the program closed the terminal before the text \
         appeared\n\
         --- final screen ---\n\
         size: 40x6  cursor: 0,2\n\
         Hi\n\n\n\n\n\n\
         --- exited: exit code 3 ---\n"
    );
}

/// What is wrong with a step is said before the program is started, with exit
/// code 2. An empty text is on every screen, so a `--wait` for it would pass
/// where a variable is not set.
#[test]
fn inspect_refuses_a_step_that_cannot_be_done() {
    for (args, message) in [
        (&["--wait="][..], "bad --wait \"\", expected e.g. Ready"),
        (&["--wait"], "--wait needs a TEXT argument"),
        (&["--press"], "--press needs a KEY argument"),
        (&["--type"], "--type needs a TEXT argument"),
        (
            &["--press", "Foo"],
            "bad --press \"Foo\", expected e.g. j, Enter",
        ),
        (
            &["--press=Ctrl-1"],
            "bad --press \"Ctrl-1\": a terminal has no code for this combination",
        ),
    ] {
        let program = ["no-such-program"];
        let program = if args.len() == 1 && !args[0].contains('=') {
            &[][..]
        } else {
            &program[..]
        };
        let (code, out, err) = inspected(&[args, program].concat());
        assert_eq!((code, &*out), (Some(2), ""), "{args:?}: {err}");
        assert!(err.starts_with(&format!("termlens: {message}")), "{err}");
    }
}

/// The `--flag=value` spelling beside the two-argument one, as `diff
/// --color=` and `render --out=` already have it (#366).
#[test]
fn inspect_accepts_the_flag_equals_value_spelling() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect",
            "--size=60x3",
            "--timeout=5",
            "--idle=100",
            &emit,
            "hi there"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("size: 60x3") && s.contains("hi there"), "{s}");
    Ok(())
}

/// `--flag=value` is for the flags that take a value; a value attached to a
/// flag that takes none is refused with the whole token named, as `render`
/// refuses `--svg=1`. Splitting every long flag would apply `--inherit-env`
/// and drop the `nonsense`, which is the silent-wrong-answer shape the
/// spelling was added to avoid (#366).
#[test]
fn inspect_refuses_a_value_on_a_flag_that_takes_none() -> termlens::Result<()> {
    let mut t = termlens::bin!(
        "termlens",
        args(["inspect", "--inherit-env=nonsense", "/bin/echo", "hi"])
    )?;
    let status = t.wait_exit()?;
    assert_eq!(status.code(), Some(2), "{}", t.screen());
    let s = t.screen();
    assert!(
        s.contains(r#"unknown option "--inherit-env=nonsense""#),
        "the diagnostic names the whole token: {s}"
    );
    Ok(())
}

/// `--env=KEY=VALUE` splits on the *first* `=` only, and `--cwd=PATH` runs
/// the program where it says, exactly as their two-argument forms do (#366).
#[test]
fn inspect_env_equals_splits_on_the_first_equals() -> termlens::Result<()> {
    let emit = emit();
    let dir = std::env::temp_dir().join(format!("termlens-eq-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    // Wide enough that the path is one row, as in the two-argument test.
    let cwd = format!("--cwd={}", dir.display());
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect",
            "--size=200x3",
            &cwd,
            "--env=A=b=c",
            &emit,
            "[",
            "--env",
            "A",
            "] ",
            "--cwd"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("[b=c]"), "the value keeps its second `=`: {s}");
    let text = s.text();
    let shown = text.lines().find_map(|row| row.split_once("[b=c] "));
    assert!(
        shown.is_some_and(|(_, shown)| same_directory(shown, &dir)),
        "the program ran in {}: {s}",
        dir.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn help_and_version() -> termlens::Result<()> {
    let mut t = termlens::bin!("termlens", args(["--help"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    assert!(
        t.screen().contains("termlens inspect [options] <program>"),
        "{}",
        t.screen()
    );
    let mut t = termlens::bin!("termlens", args(["inspect", "--help"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    let help = t.screen().to_string();
    // The help has to say which rendering a redirect gets, or the split
    // #454 and #478 introduced is undiscoverable: both flags behave one
    // way at a prompt and another through a pipe. Needles chosen to sit
    // within one line of the 80-column help, so this pins the claim
    // rather than the line breaks.
    assert!(
        help.contains("--ansi") && help.contains("a list of colours and styles follows"),
        "`inspect --help` must say what a redirect adds below the screen:\n{help}"
    );
    let mut t = termlens::bin!("termlens", args(["--version"]))?;
    assert_eq!(t.wait_exit()?.code(), Some(0));
    assert!(
        t.screen()
            .contains(concat!("termlens ", env!("CARGO_PKG_VERSION"))),
        "{}",
        t.screen()
    );
    let mut t = termlens::bin!("termlens")?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    // Unused otherwise, but the round trip through the library is the point.
    let _: Screen = Screen::parse("size: 1x1  cursor: 0,0\n")?;
    Ok(())
}

/// Every subcommand's help names the `--flag=value` spelling the parser has
/// accepted since 0.11.2 (#515), and what exit code 2 means, as the
/// top-level help does (#514). Read through a pipe: help is plain text, and
/// a pseudo-terminal would add nothing but a wait.
#[test]
fn every_subcommand_help_names_the_attached_spelling_and_exit_code_two() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    for (subcommand, attached, exit_two) in [
        ("inspect", "--size=100x30", "Exit code 2 means inspect"),
        ("diff", "--color=never", "diff itself could not run"),
        ("render", "--out=screen.svg", "render itself could not"),
    ] {
        let out = Command::new(bin).args([subcommand, "--help"]).output()?;
        assert_eq!(out.status.code(), Some(0), "{subcommand} --help");
        let help = String::from_utf8_lossy(&out.stdout);
        assert!(
            help.contains("attached with `=`") && help.contains(attached),
            "`{subcommand} --help` must name the attached spelling:\n{help}"
        );
        assert!(
            help.contains(exit_two) && help.contains("bad arguments"),
            "`{subcommand} --help` must say what exit code 2 means:\n{help}"
        );
    }
    Ok(())
}

#[test]
fn subcommand_version_prints_same_string_as_top_level() -> termlens::Result<()> {
    // The top-level version string is the reference.
    let mut top = termlens::bin!("termlens", args(["--version"]))?;
    assert_eq!(top.wait_exit()?.code(), Some(0));
    let expected = concat!("termlens ", env!("CARGO_PKG_VERSION"));

    for subcommand in ["diff", "render", "inspect"] {
        let mut t = termlens::bin!("termlens", args([subcommand, "--version"]))?;
        assert_eq!(
            t.wait_exit()?.code(),
            Some(0),
            "`termlens {subcommand} --version` exited non-zero"
        );
        assert!(
            t.screen().contains(expected),
            "`termlens {subcommand} --version` output:\n{}",
            t.screen()
        );
    }
    Ok(())
}

/// `inspect … > file` is a saved screen (#340): the screen alone goes to
/// stdout and the trailer to stderr, so the file a redirect captures is
/// what `render` and `diff` read. Driven without a PTY here on purpose —
/// through one, both streams land on the same screen and the split is
/// invisible.
#[test]
fn inspect_stdout_is_a_saved_screen_and_the_trailer_is_on_stderr() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let out = Command::new(bin)
        .args(["inspect", "--size", "20x3", &emit(), "hi there"])
        .output()?;
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).expect("utf-8");
    let stderr = String::from_utf8(out.stderr).expect("utf-8");
    assert!(stdout.starts_with("size: 20x3  cursor: "), "{stdout:?}");
    assert!(stdout.contains("hi there"), "{stdout:?}");
    assert!(
        stdout.contains("styles:"),
        "a redirect keeps the styles block: {stdout:?}"
    );
    assert!(!stdout.contains("---"), "no trailer on stdout: {stdout:?}");
    assert_eq!(
        stderr.trim_end(),
        "--- exited: exit code 0 ---",
        "{stderr:?}"
    );
    // What the library reads from it is the screen inspect saw.
    let parsed = Screen::parse(&stdout)?;
    assert_eq!(parsed.size(), (20, 3));
    assert_eq!(parsed.find("hi there"), Some((0, 0)));

    // And the CLI reads its own output back: render, and diff against itself.
    let path =
        std::env::temp_dir().join(format!("termlens-cli-inspect-{}.txt", std::process::id()));
    std::fs::write(&path, &stdout)?;
    let file = path.to_str().unwrap();
    let render = Command::new(bin)
        .args(["render", "--text", file])
        .output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    let diff = Command::new(bin).args(["diff", file, file]).output()?;
    assert_eq!(diff.status.code(), Some(0), "{diff:?}");

    // A file a 0.10 inspect saved — trailer on stdout — still reads.
    let old = path.with_extension("old.txt");
    std::fs::write(&old, format!("{stdout}--- exited: exit code 0 ---\n"))?;
    let render = Command::new(bin)
        .args(["render", "--text", old.to_str().unwrap()])
        .output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    let diff = Command::new(bin)
        .args(["diff", file, old.to_str().unwrap()])
        .output()?;
    assert_eq!(
        diff.status.code(),
        Some(0),
        "the trailer is not a row: {diff:?}"
    );
    // …while a grid row that merely starts with `---` is content.
    let dashes = path.with_extension("dashes.txt");
    std::fs::write(&dashes, "size: 20x2  cursor: 0,0\n--- not a trailer\n")?;
    let render = Command::new(bin)
        .args(["render", "--text", dashes.to_str().unwrap()])
        .output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    assert!(
        String::from_utf8_lossy(&render.stdout).contains("--- not a trailer"),
        "{render:?}"
    );
    for p in [path, old, dashes] {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// A screen saved without its `styles:` block (`assert_snapshot!(t.screen())`)
/// ends on its last row, and a program that runs `termlens inspect` in its
/// own terminal shows the trailer there. That row is content. `diff` and
/// `render` dropped it as a pre-0.11 trailer, so two screens that differ
/// only in it diffed as the same picture, exit 0. Only a line past the rows
/// the header declares is a trailer, as it is in a file a 0.10 `inspect`
/// wrote, since `Display` writes every row.
#[test]
fn a_last_row_that_reads_like_a_trailer_is_content() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-trailer-row-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let screen =
        |code: u8| format!("size: 30x3  cursor: 2,0\nhello\n--- exited: exit code {code} ---\n");
    let zero = dir.join("zero.txt");
    std::fs::write(&zero, screen(0))?;
    let one = dir.join("one.snap.new");
    std::fs::write(
        &one,
        format!(
            "---\nsource: tests/cli.rs\nexpression: t.screen()\n---\n{}",
            screen(1)
        ),
    )?;
    let (zero, one) = (zero.to_str().unwrap(), one.to_str().unwrap());

    let diff = Command::new(bin)
        .args(["diff", "--color", "never", zero, one])
        .output()?;
    assert_eq!(diff.status.code(), Some(1), "the rows differ: {diff:?}");
    assert!(
        String::from_utf8_lossy(&diff.stdout).contains("exit code 1"),
        "{diff:?}"
    );
    let render = Command::new(bin).args(["render", "--text", one]).output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    assert_eq!(
        String::from_utf8_lossy(&render.stdout),
        "size: 30x3  cursor: 2,0\nhello\n--- exited: exit code 1 ---\n\n\nstyles:\n(none)\n",
        "the row is rendered"
    );

    // The trailer a 0.10 `inspect` printed after every row is still not a
    // row, with or without a styles block before it.
    for old in [
        "size: 30x3  cursor: 2,0\nhello\n--- exited: exit code 0 ---\n\n--- exited: exit code 1 ---\n",
        "size: 30x3  cursor: 2,0\nhello\n--- exited: exit code 0 ---\n\n\nstyles:\n(none)\n\
         --- still running at the deadline (killed on exit) ---\n",
    ] {
        let diff = with_stdin(&["diff", zero, "-"], old);
        assert_eq!(diff.status.code(), Some(0), "{old:?}: {diff:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// `inspect --` ends the options, and it changes the outcome in exactly one
/// case: a program named like a flag (#453). Options already stop at the
/// first argument that does not begin with `-`, so without `--` such a name
/// is read as an option and refused before anything is spawned.
///
/// The two cases are told apart by *which* failure comes back. `-weird` is
/// not on PATH either way; with `--` it is looked up as a program and fails
/// to spawn, without it it never gets that far. A deleted `"--" => break`
/// arm turns the first into the second.
#[test]
fn inspect_double_dash_ends_the_options() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");

    let with = Command::new(bin)
        .args(["inspect", "--size", "20x2", "--", "-weird", "ok"])
        .output()
        .expect("termlens runs");
    assert_eq!(with.status.code(), Some(2), "{with:?}");
    let stderr = String::from_utf8_lossy(&with.stderr);
    assert!(
        stderr.contains("failed to spawn") && stderr.contains("-weird"),
        "after `--` a flag-shaped name is a program: {stderr}"
    );
    assert!(
        !stderr.contains("unknown option"),
        "`--` must stop option parsing: {stderr}"
    );

    let without = Command::new(bin)
        .args(["inspect", "--size", "20x2", "-weird", "ok"])
        .output()
        .expect("termlens runs");
    assert_eq!(without.status.code(), Some(2), "{without:?}");
    assert!(
        String::from_utf8_lossy(&without.stderr).contains("unknown option \"-weird\""),
        "without `--` the same name is an option: {without:?}"
    );

    // And the everyday case: a program after `--` runs.
    let echo = Command::new(bin)
        .args(["inspect", "--size", "20x2", "--", &emit(), "hi"])
        .output()
        .expect("termlens runs");
    assert_eq!(echo.status.code(), Some(0), "{echo:?}");
    let screen = Screen::parse(&String::from_utf8_lossy(&echo.stdout)).expect("a saved screen");
    assert_eq!(screen.find("hi"), Some((0, 0)), "{}", screen.text());
}

/// `inspect --ansi > file` is still a saved screen (#478). `--ansi` paints
/// on a terminal; a pipe writes `with_styles` so `render` and `diff` read
/// the file back, including the colour the flag was asked to keep.
#[test]
fn inspect_ansi_redirect_is_a_saved_screen() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let out = Command::new(bin)
        .args(["inspect", "--size", "30x3", "--ansi", &emit()])
        .args(["--csi", "1;31m", "red", "--csi", "0m"])
        .output()?;
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).expect("utf-8");
    assert!(
        !stdout.contains('\u{1b}'),
        "a redirect must not write C0: {stdout:?}"
    );
    let parsed = Screen::parse(&stdout).expect("stdout is a saved screen");
    assert_eq!(parsed.size(), (30, 3));
    assert_eq!(parsed.find("red"), Some((0, 0)));
    let cell = parsed.cell(0, 0).expect("the painted cell");
    assert_eq!(
        cell.style().fg,
        Color::Indexed(1),
        "{}",
        parsed.with_styles()
    );
    assert!(cell.style().bold, "{}", parsed.with_styles());
    assert!(
        stdout.contains("styles:"),
        "colour survives as the styles block: {stdout:?}"
    );

    let path = std::env::temp_dir().join(format!(
        "termlens-cli-inspect-ansi-{}.txt",
        std::process::id()
    ));
    std::fs::write(&path, &stdout)?;
    let file = path.to_str().unwrap();
    let render = Command::new(bin)
        .args(["render", "--text", file])
        .output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    let diff = Command::new(bin).args(["diff", file, file]).output()?;
    assert_eq!(diff.status.code(), Some(0), "{diff:?}");
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// `--ansi` on a terminal still paints, so a person who asked for colour
/// sees it rather than a `styles:` block. Through a PTY, stdout *is* a
/// terminal, and the outer emulator consumes the SGR — the cell is red.
#[test]
fn inspect_ansi_paints_on_a_terminal() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect", "--size", "30x3", "--ansi", &emit, "--csi", "1;31m", "red", "--csi", "0m"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("red"), "{s}");
    assert!(
        !s.contains("styles:"),
        "a terminal is painted, not described: {s}"
    );
    // This branch builds its header by hand, from the first line of the
    // plain rendering, and only then hands the grid to `to_ansi()` (#477).
    // The header is what a person scanning a CI log looks for first, and
    // nothing else pins that it survives the hand-built path.
    assert!(
        s.row_text(0).starts_with("size: 30x3"),
        "the header must lead the painted screen: {}",
        s.with_styles()
    );
    let (row, col) = s.find("red").expect("the painted word");
    let cell = s.cell(row, col).expect("the painted cell");
    assert_eq!(cell.style().fg, Color::Indexed(1), "{}", s.with_styles());
    assert!(cell.style().bold, "{}", s.with_styles());
    Ok(())
}

/// The other half of #454's split: a terminal is a person looking, so it
/// gets the plain text it always got. Without this, "a redirect keeps its
/// styles" collapses into "everything carries a styles block", which is
/// the noise #454 weighed and did not want at a prompt — and nothing else
/// here would notice the difference, because every other test in this file
/// reads `inspect` through a pipe.
#[test]
fn inspect_on_a_terminal_stays_plain() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        args(["inspect", "--size", "30x3", &emit, "--csi", "1;31m", "red", "--csi", "0m"])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("red"), "{s}");
    assert!(
        !s.contains("styles:"),
        "a terminal gets what it always got, not a saved screen: {s}"
    );
    Ok(())
}

/// `inspect … > file` used to write the plain rendering, so two screens
/// that differed only in colour compared as the same picture (#454).
/// The redirect is a `with_styles` snapshot now: `diff` names the run,
/// and the file still round-trips through `render` — including one a
/// 0.10 inspect saved, trailer on stdout.
#[test]
fn inspect_redirect_keeps_styles_so_diff_sees_a_colour_change() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let emit = emit();
    let inspect = |sgr: &str| {
        Command::new(bin)
            .args(["inspect", "--size", "20x2", &emit])
            .args(["--csi", &format!("{sgr}m"), "red", "--csi", "0m"])
            .output()
            .expect("inspect ran")
    };
    let red = inspect("1;31");
    let green = inspect("1;32");
    assert!(red.status.success(), "{red:?}");
    assert!(green.status.success(), "{green:?}");
    let red_out = String::from_utf8(red.stdout).expect("utf-8");
    let green_out = String::from_utf8(green.stdout).expect("utf-8");
    assert!(
        red_out.contains("styles:") && green_out.contains("styles:"),
        "a redirect keeps the styles block:\n{red_out}\n{green_out}"
    );

    let red_screen = Screen::parse(&red_out).expect("red is a saved screen");
    let green_screen = Screen::parse(&green_out).expect("green is a saved screen");
    let red_cell = red_screen.cell(0, 0).expect("the painted cell");
    let green_cell = green_screen.cell(0, 0).expect("the painted cell");
    assert_eq!(
        red_cell.style().fg,
        Color::Indexed(1),
        "{}",
        red_screen.with_styles()
    );
    assert_eq!(
        green_cell.style().fg,
        Color::Indexed(2),
        "{}",
        green_screen.with_styles()
    );
    assert!(red_cell.style().bold && green_cell.style().bold);

    let dir = std::env::temp_dir().join(format!(
        "termlens-cli-inspect-styles-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    let red_path = dir.join("red.snap");
    let green_path = dir.join("green.snap");
    std::fs::write(&red_path, &red_out)?;
    std::fs::write(&green_path, &green_out)?;
    let red_file = red_path.to_str().unwrap();
    let green_file = green_path.to_str().unwrap();

    let diff = Command::new(bin)
        .args(["diff", "--color", "never", red_file, green_file])
        .output()?;
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    let diff_out = String::from_utf8_lossy(&diff.stdout);
    assert!(
        diff_out.contains("styles:") && diff_out.contains("fg=1") && diff_out.contains("fg=2"),
        "diff names the colour change: {diff_out}"
    );

    let text = Command::new(bin)
        .args(["render", "--text", red_file])
        .output()?;
    assert_eq!(text.status.code(), Some(0), "{text:?}");
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("styles:"),
        "{text:?}"
    );
    let json = Command::new(bin)
        .args(["render", "--json", red_file])
        .output()?;
    assert_eq!(json.status.code(), Some(0), "{json:?}");
    let document = String::from_utf8(json.stdout).expect("utf-8 JSON");
    let from_json: Screen = serde_json::from_str(&document).expect("a termlens Screen");
    assert_eq!(
        from_json.cell(0, 0).expect("the painted cell").style().fg,
        Color::Indexed(1),
        "{}",
        from_json.with_styles()
    );

    // A file a 0.10 inspect saved — trailer on stdout — still reads.
    let old = dir.join("old.snap");
    std::fs::write(&old, format!("{red_out}--- exited: exit code 0 ---\n"))?;
    let render = Command::new(bin)
        .args(["render", "--text", old.to_str().unwrap()])
        .output()?;
    assert_eq!(render.status.code(), Some(0), "{render:?}");
    let against_old = Command::new(bin)
        .args(["diff", red_file, old.to_str().unwrap()])
        .output()?;
    assert_eq!(
        against_old.status.code(),
        Some(0),
        "the trailer is not a row: {against_old:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The compatibility corpus (#327): every saved screen a published release
/// wrote — text and JSON — is a file this CLI reads. The library's
/// `tests/compat.rs` holds the round trips; this is the fourth check it
/// names, from the tool's side.
#[test]
fn every_corpus_file_renders() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../termlens/tests/compat");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&root)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|p| p.is_dir())
        .flat_map(|dir| std::fs::read_dir(dir).expect("a version directory"))
        .map(|entry| entry.expect("a corpus file").path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt" || e == "json"))
        .collect();
    files.sort();
    assert!(
        files.len() >= 12,
        "the 0.10.1 corpus alone is twelve files, found {}",
        files.len()
    );
    for file in files {
        let out = Command::new(bin)
            .args(["render", "--text", file.to_str().unwrap()])
            .output()?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}: {}",
            file.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.starts_with("size: "), "{}: {text}", file.display());
    }
    Ok(())
}

/// `render` writes each rendering as it is made rather than building it
/// whole first (#777), and the bytes are the ones it printed before: the
/// library's own rendering of the screen it read — the text format and the
/// pretty JSON each with one newline after it, the SVG, HTML and ANSI as
/// they are — on stdout and through `--out`, for the corpus screens of the
/// last release and every extra 0.11.6 shape. `diff` likewise prints the
/// diff's own text with exactly one newline after it.
#[test]
fn render_and_diff_print_the_library_rendering_byte_for_byte() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let compat = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../termlens/tests/compat");
    let mut files: Vec<std::path::PathBuf> = ["0.11.10", "0.11.6"]
        .iter()
        .flat_map(|version| std::fs::read_dir(compat.join(version)).expect("a version directory"))
        .map(|entry| entry.expect("a corpus file").path())
        .collect();
    files.sort();
    assert!(files.len() >= 24, "{files:?}");
    let dir = std::env::temp_dir().join(format!("termlens-render-bytes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let written = dir.join("out");
    let read = |path: &std::path::Path| -> Screen {
        let text = std::fs::read_to_string(path)
            .expect("a corpus file")
            .replace("\r\n", "\n");
        if path.extension().is_some_and(|e| e == "json") {
            serde_json::from_str(&text).expect("a JSON screen")
        } else {
            Screen::parse(&text).expect("a text screen")
        }
    };
    for file in &files {
        let screen = read(file);
        let path = file.to_str().unwrap();
        for (flag, expected) in [
            ("--text", format!("{}\n", screen.with_styles())),
            (
                "--json",
                format!("{}\n", serde_json::to_string_pretty(&screen).unwrap()),
            ),
            ("--svg", screen.to_svg()),
            ("--html", screen.to_html()),
            ("--ansi", screen.to_ansi()),
        ] {
            let out = Command::new(bin)
                .args(["render", flag, path])
                .output()
                .expect("termlens runs");
            assert_eq!(out.status.code(), Some(0), "{flag} {path}: {out:?}");
            assert!(out.stdout == expected.as_bytes(), "{flag} {path} on stdout");
            let out = Command::new(bin)
                .args(["render", flag, "--out", written.to_str().unwrap(), path])
                .output()
                .expect("termlens runs");
            assert_eq!(out.status.code(), Some(0), "{flag} {path}: {out:?}");
            assert!(
                std::fs::read(&written).unwrap() == expected.as_bytes(),
                "{flag} {path} through --out"
            );
        }
    }

    let (plain, styled) = (
        compat.join("0.11.10/plain.txt"),
        compat.join("0.11.10/styled.txt"),
    );
    for (a, b) in [(&plain, &styled), (&plain, &plain)] {
        let diff = read(a).diff(&read(b)).to_string();
        let expected = if diff.ends_with('\n') {
            diff
        } else {
            format!("{diff}\n")
        };
        let out = Command::new(bin)
            .args(["diff", "--color", "never"])
            .arg(a)
            .arg(b)
            .output()
            .expect("termlens runs");
        assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run the CLI with `input` on standard input, and without a PTY: a pipe is
/// the whole point of `-`, and through a PTY there is no EOF to read to.
fn with_stdin(args: &[&str], input: impl AsRef<[u8]>) -> std::process::Output {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn termlens");
    // A broken pipe here is a *result*, not a failure. `diff - -` refuses its
    // arguments before reading anything, so the child can exit and close the
    // pipe before this write lands — the faster the refusal, the likelier it
    // is. The stress workflow found it on both Linux shards while it never
    // reproduced locally, because on an idle machine the bytes reach the
    // pipe buffer first. The child's exit code and stderr are what the
    // callers assert; whether it read the input is the child's business.
    let mut pipe = child.stdin.take().expect("a stdin pipe");
    match pipe.write_all(input.as_ref()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(e) => panic!("write to the child's stdin: {e}"),
    }
    drop(pipe);
    child.wait_with_output().expect("the child's output")
}

/// A saved screen most often arrives on a pipe — out of a CI log, or from
/// the tool that made it a moment earlier — and `-` is the convention for
/// that (#317).
#[test]
fn render_and_diff_read_a_screen_from_stdin() -> termlens::Result<()> {
    let before = std::fs::read_to_string(data("before.snap"))?;
    let after = std::fs::read_to_string(data("after.snap.new"))?;

    // `render --text -` is `render --text before.snap`, byte for byte.
    let piped = with_stdin(&["render", "--text", "-"], &before);
    assert_eq!(piped.status.code(), Some(0), "{piped:?}");
    let from_file = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--text", &data("before.snap")])
        .output()?;
    assert_eq!(
        piped.stdout, from_file.stdout,
        "the pipe and the path are the same screen"
    );

    // `diff` takes it as either operand, and the direction is the argument
    // order, not which one came off the pipe.
    let right = with_stdin(
        &["diff", "--color", "never", &data("before.snap"), "-"],
        &after,
    );
    assert_eq!(right.status.code(), Some(1), "{right:?}");
    let left = with_stdin(
        &["diff", "--color", "never", "-", &data("after.snap.new")],
        &before,
    );
    assert_eq!(left.status.code(), Some(1), "{left:?}");
    assert_eq!(right.stdout, left.stdout, "same two screens, same diff");
    assert!(
        String::from_utf8_lossy(&right.stdout).contains("Counter: 1"),
        "{}",
        String::from_utf8_lossy(&right.stdout)
    );

    // And a pipe that is not a screen is named as stdin, not as a file `-`.
    let junk = with_stdin(&["render", "--text", "-"], "not a saved screen\n");
    assert_eq!(junk.status.code(), Some(2), "{junk:?}");
    let stderr = String::from_utf8_lossy(&junk.stderr);
    assert!(stderr.contains("<stdin>"), "{stderr}");
    Ok(())
}

/// A saved screen whose cell carried an escape sequence drove the terminal
/// of whoever rendered it: `render --text` wrote the OSC that set the window
/// title and the `ESC [2J` that cleared the screen straight to stdout, and
/// then refused its own output as input (#582). The reader now refuses the
/// file, so nothing reaches stdout and the tool exits 2 naming the cell.
#[test]
fn a_saved_screen_cannot_drive_the_terminal_that_renders_it() {
    let screen = Screen::parse("size: 8x1  cursor: 0,0\nhi").expect("a saved screen");
    let mut value = serde_json::to_value(&screen).expect("serializes");
    value["cells"][0][1]["contents"] = "\u{1b}]0;PWNED\u{7}\u{1b}[2Jh".into();
    let document = value.to_string();
    let before = data("before.snap");
    for args in [
        &["render", "--text", "-"][..],
        &["render", "--ansi", "-"],
        &["diff", "--color", "never", "-", &before],
    ] {
        let out = with_stdin(args, &document);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(
            !out.stdout.contains(&0x1b),
            "{args:?} wrote an escape: {out:?}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("cell 0,1") && stderr.contains("control character"),
            "{args:?}: {stderr}"
        );
    }
}

/// Standard input is read once, so it can be one of `diff`'s operands and
/// not both — said plainly rather than left to look like an empty screen.
#[test]
fn diff_refuses_two_stdin_operands() -> termlens::Result<()> {
    let out = with_stdin(&["diff", "-", "-"], "size: 1x1  cursor: 0,0\n\n");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("only one of the two screens can be `-`"),
        "one line, naming the reason: {stderr}"
    );
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    Ok(())
}

/// An empty value is what a shell hands over when a variable is unset, so
/// `--out=$DEST` with `DEST` never assigned is the way this arrives. Every
/// other `=`-spelled flag names itself when handed one; `--out=` reported
/// the filesystem's complaint about `""` instead (#451).
#[test]
fn render_empty_out_value_names_the_flag() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let out = Command::new(bin)
        .args(["render", "--text", "--out=", &data("before.snap")])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr, "termlens: --out needs a PATH argument\n");
    Ok(())
}

/// `inspect --help` calls `--cwd`'s argument DIR, beside a paragraph about the
/// `PATH` variable, so the diagnostic for a missing one says DIR as well.
#[test]
fn inspect_cwd_without_a_value_names_its_argument_dir() -> termlens::Result<()> {
    use std::process::Command;
    let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["inspect", "--cwd"])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr, "termlens: --cwd needs a DIR argument\n");
    Ok(())
}

/// `render --out` exists because every caller was writing `> file.svg`, and
/// a redirect truncates the file before termlens runs — so a failing render
/// leaves an empty file where a bug report expected an image (#313).
#[test]
fn render_out_writes_the_file_and_creates_none_when_the_render_fails() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-render-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;

    let written = dir.join("screen.svg");
    let out = Command::new(bin)
        .args([
            "render",
            "--svg",
            "--out",
            written.to_str().expect("utf-8 path"),
            &data("before.snap"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.is_empty(), "--out means not stdout: {out:?}");
    let to_stdout = Command::new(bin)
        .args(["render", "--svg", &data("before.snap")])
        .output()?;
    assert_eq!(
        std::fs::read(&written)?,
        to_stdout.stdout,
        "the same bytes stdout would have carried"
    );
    // Again over the file now there, which is replaced whole — on Windows
    // too, where the rename onto an existing file has rules of its own —
    // with nothing left beside it.
    let text = Command::new(bin)
        .args(["render", "--text", &data("before.snap")])
        .output()?;
    let out = Command::new(bin)
        .args([
            "render",
            "--text",
            "--out",
            written.to_str().expect("utf-8 path"),
            &data("before.snap"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(std::fs::read(&written)?, text.stdout);
    assert_eq!(std::fs::read_dir(&dir)?.count(), 1, "only the file itself");

    // An unreadable input: exit 2, and nothing where the file would go.
    let junk = dir.join("junk.txt");
    std::fs::write(&junk, "not a saved screen\n")?;
    let missing = dir.join("never-written.svg");
    let out = Command::new(bin)
        .args([
            "render",
            "--svg",
            "--out",
            missing.to_str().expect("utf-8 path"),
            junk.to_str().expect("utf-8 path"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        !missing.exists(),
        "a failing render left a file behind: {}",
        missing.display()
    );

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// An empty directory of this test's own under the system's temporary one.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termlens-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// The names in `dir`, sorted.
fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("the directory lists")
        .map(|entry| {
            let entry = entry.expect("an entry");
            entry.file_name().to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

/// `render FORMAT --out PATH SNAP` under the smallest file size limit there
/// is, one block: 512 bytes, or 1 KiB in some shells.
#[cfg(unix)]
fn render_out_at_a_size_limit(
    format: &str,
    path: &std::path::Path,
    snap: &str,
) -> std::io::Result<std::process::Output> {
    std::process::Command::new("sh")
        .args([
            "-c",
            "ulimit -f 1; exec \"$0\" render \"$1\" --out \"$2\" \"$3\"",
            env!("CARGO_BIN_EXE_termlens"),
            format,
        ])
        .arg(path)
        .arg(snap)
        .output()
}

/// A write that fails part way leaves the file `--out` names as it was.
/// The file used to be truncated before the write, so a full disk or a
/// file size limit left the start of the new rendering where the old one
/// had been, though `--help` promises `--out` does not. Whatever the file
/// held, and however long its name is: a name of 255 bytes, the most a file
/// system takes, left no room for that of a file beside it (#928).
#[test]
#[cfg(unix)]
fn render_out_leaves_the_file_as_it_was_when_the_write_fails() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let snap = data("before.snap");
    let dir = scratch("render-out-fails");
    let full = Command::new(bin)
        .args(["render", "--json", &snap])
        .output()?;
    assert!(full.stdout.len() > 4096, "longer than the limit");

    let long = "x".repeat(255);
    for name in ["shot.json", &long] {
        let shot = dir.join(name);
        for old in [
            // Shorter than the limit, between the limit and the rendering,
            // and longer than both: past the limit nothing can be written,
            // inside the file either.
            "the previous rendering\n".to_owned(),
            "old\n".repeat(700),
            "old\n".repeat(full.stdout.len()),
        ] {
            std::fs::write(&shot, &old)?;
            let out = render_out_at_a_size_limit("--json", &shot, &snap)?;
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains(&format!("{name}: ")), "{out:?}");
            assert!(
                std::fs::read_to_string(&shot)? == old,
                "a failed write spoiled the file of {} bytes",
                old.len()
            );
            assert_eq!(names(&dir), [name], "a file was left behind");

            // Whole, the rendering takes the file over.
            let out = Command::new(bin)
                .args(["render", "--json", "--out", shot.to_str().unwrap(), &snap])
                .output()?;
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(std::fs::read(&shot)? == full.stdout, "{} bytes", old.len());
            assert_eq!(names(&dir), [name], "a file was left behind");
        }
        std::fs::remove_file(&shot)?;
    }

    // A device is written as the rendering comes: it has no old contents.
    let out = Command::new(bin)
        .args(["render", "--json", "--out", "/dev/null", &snap])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A write that fails where there was no file leaves none, under its own
/// name or another (#927). The limit's signal, `SIGXFSZ`, ended the run
/// before it could clean up. Through a symbolic link that points nowhere,
/// what goes is the file made, and the link stays.
#[test]
#[cfg(unix)]
fn render_out_leaves_no_file_when_the_write_fails() -> termlens::Result<()> {
    let dir = scratch("render-out-none");
    // Each is longer than 1 KiB.
    for format in ["--svg", "--json"] {
        let out = render_out_at_a_size_limit(format, &dir.join("shot"), &data("before.snap"))?;
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("shot: "),
            "{out:?}"
        );
        assert_eq!(names(&dir), [""; 0]);
    }

    let link = dir.join("link");
    std::os::unix::fs::symlink("nowhere-yet", &link)?;
    let out = render_out_at_a_size_limit("--json", &link, &data("before.snap"))?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(names(&dir), ["link"]);
    assert_eq!(std::fs::read_link(&link)?.to_str(), Some("nowhere-yet"));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The file `--out` names stays the same file: only its contents change. A
/// new file renamed over it took its permissions and nothing else, so a
/// second name kept the old rendering, and the group became the caller's
/// own (#912).
#[test]
#[cfg(unix)]
fn render_out_keeps_the_links_group_and_permissions_of_the_file() -> termlens::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::Command;
    let dir = scratch("render-out-keeps");
    let shot = dir.join("shot.txt");
    std::fs::write(&shot, "the previous rendering\n")?;
    let render = |path: &std::path::Path| -> std::io::Result<()> {
        let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", "--out", path.to_str().unwrap()])
            .arg(data("before.snap"))
            .output()?;
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(std::fs::read_to_string(path)?.starts_with("size: 30x4"));
        Ok(())
    };

    let second = dir.join("second-name.txt");
    std::fs::hard_link(&shot, &second)?;
    std::fs::set_permissions(&shot, std::fs::Permissions::from_mode(0o640))?;
    // Another of the caller's groups than the one a new file here would get,
    // where there is one that the system lets the caller hand a file to.
    let groups = Command::new("id").arg("-G").output()?;
    let gid = std::fs::metadata(&shot)?.gid();
    String::from_utf8_lossy(&groups.stdout)
        .split_whitespace()
        .filter_map(|group| group.parse().ok())
        .find(|&group: &u32| {
            group != gid && std::os::unix::fs::chown(&shot, None, Some(group)).is_ok()
        });
    let before = std::fs::metadata(&shot)?;

    render(&shot)?;
    let after = std::fs::metadata(&shot)?;
    assert_eq!(after.nlink(), 2, "the second name was cut off");
    assert_eq!(std::fs::read(&second)?, std::fs::read(&shot)?);
    assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
    assert_eq!(after.permissions().mode() & 0o7777, 0o640);

    // A symbolic link is followed: its target is written, the link kept.
    let link = dir.join("link.txt");
    std::os::unix::fs::symlink("shot.txt", &link)?;
    std::fs::write(&shot, "the previous rendering\n")?;
    render(&link)?;
    assert!(std::fs::symlink_metadata(&link)?.file_type().is_symlink());
    assert_eq!(names(&dir), ["link.txt", "second-name.txt", "shot.txt"]);

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The ACL of the file `--out` names, and its other extended attributes,
/// are what they were (#912). A new file had none of them, so the owning
/// group gained the write access that only the ACL's mask showed in the
/// mode; and in a directory with a default ACL the new file brought that
/// one along, which let a group read a file that had no ACL.
#[test]
#[cfg(target_os = "linux")]
fn render_out_keeps_the_acl_and_attributes_of_the_file() -> termlens::Result<()> {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// `None` where the file has no such attribute.
    fn attribute(path: &Path, name: &CStr) -> Option<Vec<u8>> {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut value = vec![0u8; 1024];
        // SAFETY: both names are C strings, and `value` is written up to the
        // length given with it.
        #[allow(unsafe_code)]
        let len = unsafe {
            libc::getxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        };
        value.truncate(usize::try_from(len).ok()?);
        Some(value)
    }
    /// Whether the file system took it.
    fn set(path: &Path, name: &CStr, value: &[u8]) -> bool {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: both names are C strings, and `value` is read up to the
        // length given with it.
        #[allow(unsafe_code)]
        let rc = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        };
        rc == 0
    }
    /// `user::rw-`, `group::r--`, `group:4242:rw-`, `mask::rw-`,
    /// `other::r--` as Linux keeps it: a version, then a tag, a permission
    /// and an id for each entry (`posix_acl_xattr.h`).
    fn acl() -> Vec<u8> {
        const NO_ID: u32 = u32::MAX;
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, permission, id) in [
            (0x01u16, 6u16, NO_ID),
            (0x04, 4, NO_ID),
            (0x08, 6, 4242),
            (0x10, 6, NO_ID),
            (0x20, 4, NO_ID),
        ] {
            acl.extend(tag.to_le_bytes());
            acl.extend(permission.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        acl
    }
    const ACCESS: &CStr = c"system.posix_acl_access";
    const NOTE: &CStr = c"user.note";

    let dir = scratch("render-out-acl");
    let render = |path: &Path| -> std::io::Result<()> {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", "--out", path.to_str().unwrap()])
            .arg(data("before.snap"))
            .output()?;
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(std::fs::read_to_string(path)?.starts_with("size: 30x4"));
        Ok(())
    };

    let noted = dir.join("noted.txt");
    std::fs::write(&noted, "the previous rendering\n")?;
    if set(&noted, NOTE, b"mine") {
        render(&noted)?;
        assert_eq!(attribute(&noted, NOTE).as_deref(), Some(&b"mine"[..]));
    }

    // The rest is for a file system with ACLs, as those of Linux are but
    // for a few in containers.
    let shared = dir.join("shared.txt");
    std::fs::write(&shared, "the previous rendering\n")?;
    if set(&shared, ACCESS, &acl()) {
        render(&shared)?;
        assert_eq!(attribute(&shared, ACCESS), Some(acl()));
    }

    let private = dir.join("private.txt");
    std::fs::write(&private, "the previous rendering\n")?;
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o640))?;
    if set(&dir, c"system.posix_acl_default", &acl()) {
        render(&private)?;
        assert_eq!(attribute(&private, ACCESS), None, "the directory's ACL");
        let mode = std::fs::metadata(&private)?.permissions().mode();
        assert_eq!(mode & 0o7777, 0o640);
    }

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A screen whose JSON takes a debug build long enough to write that a test
/// can look at the file, or end the run, in the middle.
fn slow_to_write(dir: &std::path::Path) -> std::path::PathBuf {
    let snap = dir.join("large.snap");
    let rows = ["ab".repeat(100), String::new()].join("\n").repeat(200);
    std::fs::write(&snap, format!("size: 200x200  cursor: 0,0\n{rows}")).expect("the screen");
    snap
}

/// A rendering written over a private file is in that file and in no other.
/// It went to a file beside it first, made with the default mode, where any
/// user who could reach the directory could read it (#913).
#[test]
fn render_out_puts_the_rendering_in_no_other_file() -> termlens::Result<()> {
    let inputs = scratch("render-out-private-in");
    let snap = slow_to_write(&inputs);
    let dir = scratch("render-out-private");
    let shot = dir.join("shot.json");
    std::fs::write(&shot, "the previous rendering\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shot, std::fs::Permissions::from_mode(0o600))?;
    }
    let mut render = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--json", "--out"])
        .args([&shot, &snap])
        .spawn()?;
    let mut seen = std::collections::BTreeSet::new();
    let status = loop {
        seen.extend(names(&dir));
        if let Some(status) = render.try_wait()? {
            break status;
        }
    };
    assert_eq!(status.code(), Some(0));
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["shot.json"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&shot)?.permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
    }
    for dir in [inputs, dir] {
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}

/// A run that `SIGTERM` ends in the middle of the write leaves the file whole
/// and nothing beside it (#927). It finishes the write first: the file held
/// some of each rendering otherwise, and the one renamed over it stayed
/// behind under its own name.
///
/// Whoever starts a run with the signal blocked, which a program inherits,
/// has it blocked for the whole of the run: it does not end it at all.
#[test]
#[cfg(unix)]
fn render_out_finishes_the_write_a_signal_finds_it_in() -> termlens::Result<()> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let inputs = scratch("render-out-signal-in");
    let snap = slow_to_write(&inputs);
    let dir = scratch("render-out-signal");
    let shot = dir.join("shot.json");
    let old = "the previous rendering\n";
    let whole = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--json"])
        .arg(&snap)
        .output()?;
    for blocked in [false, true] {
        std::fs::write(&shot, old)?;
        let mut render = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"));
        render
            .args(["render", "--json", "--out"])
            .args([&shot, &snap]);
        if blocked {
            // SAFETY: the hook runs between fork and exec, where the three
            // calls it makes are allowed, on a set of its own.
            #[allow(unsafe_code)]
            unsafe {
                render.pre_exec(|| {
                    let mut set: libc::sigset_t = std::mem::zeroed();
                    libc::sigemptyset(&mut set);
                    libc::sigaddset(&mut set, libc::SIGTERM);
                    libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                    Ok(())
                });
            }
        }
        let mut render = render.spawn()?;
        // The write is under way once the file has grown, or another is
        // there.
        let started = std::time::Instant::now();
        while std::fs::metadata(&shot)?.len() <= old.len() as u64 && names(&dir).len() == 1 {
            assert!(started.elapsed().as_secs() < 60, "the write never began");
            std::thread::yield_now();
        }
        // SAFETY: `kill` takes two integers. The child has not been waited
        // for, so its id is still its own.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(render.id() as libc::pid_t, libc::SIGTERM);
        }
        let status = render.wait()?;
        // A machine slow to get here may find the write over, and the run
        // too.
        let ended = status.signal() == Some(libc::SIGTERM) && !blocked;
        assert!(ended || status.success(), "blocked {blocked}: {status:?}");
        assert_eq!(names(&dir), ["shot.json"]);
        let written = std::fs::read(&shot)?;
        assert!(
            written == whole.stdout || (written == old.as_bytes() && !blocked),
            "blocked {blocked}: {} bytes, not the {} of the rendering",
            written.len(),
            whole.stdout.len()
        );
    }
    for dir in [inputs, dir] {
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}

/// `--out -` is stdout, the same stream every other `-` operand already
/// is (#469). `--out` used to take it as a filename, so `render --out -`
/// wrote `./-` and printed nothing — exit 0, and a file most shells make
/// awkward to delete. `./-` is still a file named `-`.
#[test]
fn render_out_dash_writes_to_stdout_and_creates_no_file() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-render-out-dash-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let snap = data("before.snap");
    let dash = dir.join("-");

    let to_stdout = Command::new(bin)
        .args(["render", "--text", &snap])
        .output()?;
    assert_eq!(to_stdout.status.code(), Some(0), "{to_stdout:?}");

    // Both spellings arrive at the same string; the cwd is the temp dir so
    // a regression that writes `./-` is visible here, not in the suite root.
    let spaced = Command::new(bin)
        .current_dir(&dir)
        .args(["render", "--text", "--out", "-", &snap])
        .output()?;
    assert_eq!(spaced.status.code(), Some(0), "{spaced:?}");
    assert_eq!(
        spaced.stdout, to_stdout.stdout,
        "the same bytes stdout would have carried"
    );
    assert!(
        !dash.exists(),
        "--out - created a file named -: {}",
        dash.display()
    );

    let equals = Command::new(bin)
        .current_dir(&dir)
        .args(["render", "--text", "--out=-", &snap])
        .output()?;
    assert_eq!(equals.status.code(), Some(0), "{equals:?}");
    assert_eq!(
        equals.stdout, to_stdout.stdout,
        "--out=- is the same stream"
    );
    assert!(
        !dash.exists(),
        "--out=- created a file named -: {}",
        dash.display()
    );

    let out = Command::new(bin)
        .current_dir(&dir)
        .args(["render", "--text", "--out", "./-", &snap])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.is_empty(), "--out ./- means not stdout: {out:?}");
    assert_eq!(
        std::fs::read(&dash)?,
        to_stdout.stdout,
        "./- is a file named -"
    );

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The operand is the whole input: two of them are ambiguous, and the last
/// silently winning is how a stale path renders a screen nobody named —
/// with `--out` there is nothing on screen to reveal it (#364).
#[test]
fn render_refuses_a_second_operand() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-render-operands-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let a = dir.join("a.snap");
    let b = dir.join("b.snap");
    std::fs::write(&a, "size: 10x1  cursor: 0,0\nhi\n")?;
    std::fs::write(&b, "size: 10x1  cursor: 0,0\nbye\n")?;

    let out = Command::new(bin)
        .args([
            "render",
            "--text",
            a.to_str().expect("utf-8 path"),
            b.to_str().expect("utf-8 path"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Usage: termlens render"), "{stderr}");
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("bye"),
        "the last operand must not win: {out:?}"
    );

    // `--out` is where the bug was invisible, so this is the case that
    // matters: exit 2 and no file, not the wrong screen in the right one.
    let shot = dir.join("shot.svg");
    let out = Command::new(bin)
        .args([
            "render",
            "--svg",
            "--out",
            shot.to_str().expect("utf-8 path"),
            a.to_str().expect("utf-8 path"),
            b.to_str().expect("utf-8 path"),
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        !shot.exists(),
        "a refused render left a file behind: {}",
        shot.display()
    );

    // A `-` beside a path is refused before stdin is read: the diagnostic
    // is the usage, not a complaint about what the pipe carried.
    let out = with_stdin(
        &["render", "--text", "-", a.to_str().expect("utf-8 path")],
        "not a saved screen\n",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Usage: termlens render"), "{stderr}");
    assert!(!stderr.contains("<stdin>"), "stdin was read: {stderr}");

    // And one operand remains exactly the command it was.
    let out = Command::new(bin)
        .args(["render", "--text", a.to_str().expect("utf-8 path")])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("hi"),
        "{out:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// One format and one `--out` (#450): the flag-position twin of #364. Two
/// formats are a contradiction, not a preference — `--svg --html` asked for
/// an SVG and got HTML at exit 0 — and two `--out`s wrote the last and said
/// nothing about the first. Refused like a second operand, with the
/// conflict named, and before anything is opened.
#[test]
fn render_refuses_a_second_format_or_a_second_out() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let dir = std::env::temp_dir().join(format!("termlens-render-twice-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let a = dir.join("a.snap");
    std::fs::write(&a, "size: 10x1  cursor: 0,0\nhi\n")?;
    let a = a.to_str().expect("utf-8 path").to_string();

    // Two formats, different and identical.
    for (first, second, named) in [
        ("--svg", "--html", "--svg and --html are two formats"),
        ("--text", "--json", "--text and --json are two formats"),
        ("--svg", "--svg", "--svg is given twice"),
    ] {
        let out = Command::new(bin)
            .args(["render", first, second, &a])
            .output()?;
        assert_eq!(out.status.code(), Some(2), "{first} {second}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(named),
            "{first} {second} must name the conflict: {stderr}"
        );
        assert!(stderr.contains("Usage: termlens render"), "{stderr}");
        assert!(out.stdout.is_empty(), "nothing is rendered: {out:?}");
    }

    // Two `--out`s, in every mix of the two spellings, write neither file.
    let first = dir.join("first.svg");
    let second = dir.join("second.svg");
    let (f, s) = (first.to_str().unwrap(), second.to_str().unwrap());
    let eq = |p: &str| format!("--out={p}");
    for args in [
        vec!["render", "--svg", "--out", f, "--out", s, &a],
        vec!["render", "--svg", &eq(f), "--out", s, &a],
        vec!["render", "--svg", "--out", f, &eq(s), &a],
        vec!["render", "--svg", &eq(f), &eq(s), &a],
    ] {
        let out = Command::new(bin).args(&args).output()?;
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("--out is given twice"),
            "{args:?}: {stderr}"
        );
        assert!(
            !first.exists() && !second.exists(),
            "a refused render wrote a file: {args:?}"
        );
    }

    // And one of each is exactly the command it was, in both spellings.
    for args in [
        vec!["render", "--svg", "--out", f, &a],
        vec!["render", "--svg", &eq(f), &a],
    ] {
        let _ = std::fs::remove_file(&first);
        let out = Command::new(bin).args(&args).output()?;
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        let svg = std::fs::read_to_string(&first)?;
        assert!(svg.contains("<svg"), "{args:?} wrote: {svg}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The working directory is part of "how the program is normally run", and
/// `TerminalBuilder::current_dir` had no way through to the command line
/// (#312).
#[test]
fn inspect_runs_the_program_where_cwd_says() -> termlens::Result<()> {
    let emit = emit();
    let dir = std::env::temp_dir().join(format!("termlens-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    // Wide enough that the path is one row. At 60 columns this went red on
    // the macOS leg and nowhere else: the temp directory there is
    // `/private/var/folders/36/tjdph2t965j8snz9_vkdnw0r0000gn/T/…`, which
    // wraps, and a wrapped needle is a test about the width rather than
    // about --cwd.
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect",
            "--size",
            "200x3",
            "--cwd",
            dir.to_str().expect("utf-8 path"),
            &emit,
            "in: ",
            "--cwd"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    let text = s.text();
    let shown = text.lines().find_map(|row| row.split_once("in: "));
    assert!(
        shown.is_some_and(|(_, shown)| same_directory(shown, &dir)),
        "the program ran in {}: {s}",
        dir.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A directory that is not there is a one-line diagnostic naming the flag,
/// and exit 2 — not a panic, and not the builder's message about a
/// `current_dir` the caller never wrote.
#[test]
fn inspect_refuses_a_cwd_that_is_not_a_directory() -> termlens::Result<()> {
    use std::process::Command;
    let missing = std::env::temp_dir().join("termlens-no-such-directory-here");
    let _ = std::fs::remove_dir_all(&missing);
    let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args([
            "inspect",
            "--cwd",
            missing.to_str().expect("utf-8 path"),
            "true",
        ])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.lines().count(), 1, "one line: {stderr}");
    assert!(stderr.contains("--cwd"), "it names the flag: {stderr}");
    assert!(
        stderr.contains("not an existing directory"),
        "and what was wrong with it: {stderr}"
    );
    Ok(())
}

/// With no PATH in its environment, `inspect` of a bare program name says
/// what a CLI user can do — give the program's absolute path, or a PATH
/// with `--env PATH=…` — in one line naming the flag (#785). The message
/// was the library's, for code that called `env_clear()` and `.env(…)`,
/// which the user of the CLI never wrote. `--inherit-env` gives the child
/// no PATH either when there is none to inherit, so it is refused the same
/// way; each of the two remedies then runs the program.
#[test]
fn inspect_without_path_names_what_the_cli_user_can_do() {
    use std::process::Command;
    let emit = common::fixture_bin("emit");
    let dir = emit.parent().expect("a directory");
    let dir = dir.to_str().expect("utf-8 path");
    let absolute = emit.to_str().expect("utf-8 path");
    let name = format!("emit{}", std::env::consts::EXE_SUFFIX);
    let name = name.as_str();
    let inspect = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_termlens"))
            .env_remove("PATH")
            .arg("inspect")
            .args(args)
            .output()
            .expect("termlens runs")
    };
    for args in [
        &[name, "--exit", "0"][..],
        &["--inherit-env", name, "--exit", "0"],
    ] {
        let out = inspect(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stderr.lines().count(), 1, "{args:?}: one line: {stderr}");
        assert!(
            stderr.starts_with(&format!(
                "termlens: `{name}` is a bare program name and there is no PATH"
            )),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("absolute path") && stderr.contains("--env PATH="),
            "{args:?}: it names the remedies: {stderr}"
        );
        assert!(
            !stderr.contains("env_clear") && !stderr.contains(".env("),
            "{args:?}: not the builder's advice: {stderr}"
        );
    }
    let path = format!("--env=PATH={dir}");
    for args in [
        &[absolute, "--exit", "0"][..],
        &[&path, name, "--exit", "0"],
    ] {
        let out = inspect(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
    }
}

/// `inspect` exists so a test sees the screen its own program will see, so
/// the child environment starts bare; `--inherit-env` is the explicit
/// opt-in to the caller's (#367). A regression in either direction is
/// silent: the screen still renders, it is simply the wrong one.
#[test]
fn inspect_clears_the_caller_env_unless_inherit_env_is_passed() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        env("TERMLENS_INSPECT_CALLER", "zzz"),
        args([
            "inspect",
            "--size",
            "60x3",
            &emit,
            "[",
            "--env",
            "TERMLENS_INSPECT_CALLER",
            "]"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("[unset]"), "absent without --inherit-env: {s}");
    assert!(!s.contains("zzz"), "the caller's variable leaked in: {s}");

    let mut t = termlens::bin!(
        "termlens",
        env("TERMLENS_INSPECT_CALLER", "zzz"),
        args([
            "inspect",
            "--size",
            "60x3",
            "--inherit-env",
            &emit,
            "[",
            "--env",
            "TERMLENS_INSPECT_CALLER",
            "]"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    assert!(t.screen().contains("[zzz]"), "{}", t.screen());
    Ok(())
}

/// `--inherit-env` leaves out the caller's `COLUMNS` and `LINES`, which
/// curses and `tput` prefer to the terminal's size (#709): from a shell
/// that exported them, the program laid out at the shell's size, not at
/// `--size`. Given with `--env` they still reach it.
#[test]
fn inspect_inherit_env_leaves_out_the_callers_columns_and_lines() -> termlens::Result<()> {
    let emit = emit();
    let probe = [
        "[",
        "--env",
        "COLUMNS",
        " ",
        "--env",
        "LINES",
        "]",
        "CR",
        "NL",
        "--winsize",
    ];
    let run = |extra: &[&str]| -> termlens::Result<String> {
        let mut args = vec!["inspect", "--size", "40x10", "--inherit-env"];
        args.extend(extra);
        args.push(&emit);
        args.extend(probe);
        let mut t = termlens::bin!(
            "termlens",
            size(60, 14),
            env("COLUMNS", "200"),
            env("LINES", "50"),
            args(args)
        )?;
        assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
        Ok(t.screen().text())
    };
    let s = run(&[])?;
    assert!(
        s.contains("[unset unset]"),
        "the caller's size leaked in: {s}"
    );
    assert!(s.contains("40x10 px"), "{s}");
    let s = run(&["--env", "COLUMNS=40"])?;
    assert!(s.contains("[40 unset]"), "--env is not passed: {s}");
    Ok(())
}

/// `--env KEY=VALUE` sets variables in the otherwise bare child
/// environment, and splits on the **first** `=` so a value may contain
/// more of them (#367).
#[test]
fn inspect_env_sets_a_variable_and_splits_on_the_first_equals() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect",
            "--size",
            "60x3",
            "--env",
            "TERMLENS_INSPECT_SET=zzz",
            &emit,
            "[",
            "--env",
            "TERMLENS_INSPECT_SET",
            "]"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    assert!(t.screen().contains("[zzz]"), "{}", t.screen());

    // The first `=`, not the last: `A=b=c` means `A` is `b=c`.
    let mut t = termlens::bin!(
        "termlens",
        args([
            "inspect",
            "--size",
            "60x3",
            "--env",
            "TERMLENS_INSPECT_SPLIT=b=c",
            &emit,
            "[",
            "--env",
            "TERMLENS_INSPECT_SPLIT",
            "]"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    assert!(t.screen().contains("[b=c]"), "{}", t.screen());

    // The case where the two splits disagree: an empty key is refused, so
    // this cannot pass under both `split_once` and `rsplit_once` the way
    // the `[b=c]` assertion above can — the child sees `A=b=c` either way
    // and reads it back the same way. This is the assertion that bites.
    let mut t = termlens::bin!(
        "termlens",
        args(["inspect", "--size", "60x3", "--env", "=a=b", &emit, "hi"])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(2), "{}", t.screen());
    assert!(
        t.screen()
            .contains(r#"bad --env "=a=b", expected e.g. NO_COLOR=1"#),
        "an empty key is refused with the flag's own diagnostic: {}",
        t.screen()
    );
    Ok(())
}

/// `--idle` is the settle window that ends the wait, and `--timeout` is its
/// one bound: output that arrives after the window, or after the deadline,
/// is not on the snapshot (#367, #374). A regression here would be someone
/// else's flake, so this test pins both sides of the window.
#[test]
fn inspect_idle_window_decides_what_the_deadline_snapshot_holds() -> termlens::Result<()> {
    let emit = emit();
    // `first` lands well before the 3s deadline, `second` four seconds in.
    // The two sides: a 300 ms window is satisfied a moment after `first`,
    // ending the wait there with `first` only; a five-second window can
    // never be satisfied inside the deadline, so the deadline ends the wait
    // — still with `first` only, because `second` lands a second after it.
    // Neither side races the 4 s mark that way.
    // The trailing sleep keeps the child alive after its last write: a
    // write-then-exit races the platform's PTY teardown and the final bytes
    // can be lost (docs/DESIGN.md).
    let run = |idle: &str| {
        termlens::bin!(
            "termlens",
            // The harness deadline also covers the spawn (CONTRIBUTING §3),
            // so it is generous rather than tight around the CLI's own 3s.
            timeout(std::time::Duration::from_secs(30)),
            args([
                "inspect",
                "--size",
                "60x3",
                "--timeout",
                "3",
                "--idle",
                idle,
                &emit,
                "first",
                "--sleep",
                "4s",
                " second",
                "--sleep",
                "30s"
            ])
        )
    };

    let mut t = run("300")?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("first"), "{s}");
    assert!(
        !s.contains("second"),
        "the gap sits outside the window: {s}"
    );

    let started = std::time::Instant::now();
    let mut t = run("5000")?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    assert!(
        !t.screen().contains("second"),
        "the deadline ends the wait before the overdue window: {}",
        t.screen()
    );
    // The deadline is the one bound: resolving there, not three seconds then
    // a five-second window on top (which used to hold `second`, four seconds
    // in, and return around eight). The ceiling is generous; the spawn is
    // covered by the harness deadline (CONTRIBUTING §3).
    assert!(
        started.elapsed() < std::time::Duration::from_secs(6),
        "returned after {:?}: the deadline did not bound the idle window",
        started.elapsed()
    );
    Ok(())
}

/// `--timeout` is the other half of the same pair: a program that outlives
/// it is snapshotted where it stands and reported as still running, not
/// treated as an error (#367). `second` is what separates a 3s deadline
/// from the 5s default: the default would hold it, the flag must not. The
/// harness deadline is generous because it also covers the spawn
/// (CONTRIBUTING §3).
///
/// `--idle 5000` is what keeps this about `--timeout` since #374: the wait
/// now ends on the silence window too, and this child goes quiet the
/// instant it prints `first`, so the default 300ms window would end the
/// wait at 300ms whatever the deadline said — and the test would pass
/// against a `--timeout` that did nothing at all. A window above the
/// deadline can never be satisfied inside it, so the deadline is once again
/// the thing being measured, and the trailer says so.
#[test]
fn inspect_timeout_snapshots_a_program_that_outlives_it() -> termlens::Result<()> {
    let emit = emit();
    let mut t = termlens::bin!(
        "termlens",
        timeout(std::time::Duration::from_secs(30)),
        args([
            "inspect",
            "--size",
            "60x3",
            "--timeout",
            "3",
            "--idle",
            "5000",
            &emit,
            "first",
            "--sleep",
            "4s",
            " second",
            "--sleep",
            "30s"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let s = t.screen();
    assert!(s.contains("first"), "the pre-deadline output is kept: {s}");
    assert!(
        !s.contains("second"),
        "output past the 3s deadline is not the snapshot: {s}"
    );
    assert!(
        s.contains("--- still running at the deadline (killed on exit) ---"),
        "{s}"
    );
    Ok(())
}

/// The idle window ends the wait, not the deadline (#374). A program that
/// paints once and sleeps is a TUI in miniature: `--idle 200` must end the
/// wait, where the sequential version charged the whole `--timeout` and
/// only then looked at `--idle` — six seconds for a screen complete in a
/// millisecond. The ceiling is generous, and the harness deadline sixty
/// times it, so this goes red only if the wait itself moved; the harness
/// timeout also covers the spawn (CONTRIBUTING §3).
#[test]
fn inspect_resolves_on_the_idle_window_before_the_deadline() -> termlens::Result<()> {
    let emit = emit();
    let started = std::time::Instant::now();
    let mut t = termlens::bin!(
        "termlens",
        timeout(std::time::Duration::from_secs(60)),
        args([
            "inspect",
            "--size",
            "20x3",
            "--idle",
            "200",
            "--timeout",
            "30",
            &emit,
            "READY",
            "--sleep",
            "300s"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let elapsed = started.elapsed();
    let s = t.screen();
    assert!(
        s.contains("READY"),
        "the output before idleness is kept: {s}"
    );
    assert!(
        s.contains("--- still running (killed on exit) ---"),
        "the program never exited, so the trailer says so — and the window \
         ended the wait, so it does not claim the deadline did: {s}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "took {elapsed:?}: the 200ms idle window did not end the wait before the 30s deadline"
    );
    Ok(())
}

/// The other arm of the race (#374): an exit still wins, promptly and with
/// the exited trailer, even when `--idle` is far longer than the deadline —
/// the fix must not turn a program that prints and exits into one held for
/// the silence window.
#[test]
fn inspect_reports_an_exit_without_waiting_for_the_idle_window() -> termlens::Result<()> {
    let emit = emit();
    let started = std::time::Instant::now();
    let mut t = termlens::bin!(
        "termlens",
        timeout(std::time::Duration::from_secs(30)),
        args([
            "inspect",
            "--size",
            "20x3",
            "--idle",
            "30000",
            "--timeout",
            "30",
            &emit,
            "done here"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let elapsed = started.elapsed();
    let s = t.screen();
    assert!(
        s.contains("done here"),
        "the final output is the screen: {s}"
    );
    assert!(s.contains("--- exited: exit code 0 ---"), "{s}");
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "took {elapsed:?} for a program that exited at once"
    );
    Ok(())
}

/// The deadline is still the bound when the idle window never opens (#374):
/// a program that keeps talking is snapshotted where it stands and reported
/// as still running, and the wait is not cut short by the fix. The 1s
/// deadline is the wait that must expire, and the child keeps it from
/// opening — the outer deadline stays generous all the same.
#[test]
fn inspect_chatter_waits_for_the_deadline_and_says_still_running() -> termlens::Result<()> {
    let emit = emit();
    let started = std::time::Instant::now();
    let mut t = termlens::bin!(
        "termlens",
        timeout(std::time::Duration::from_secs(30)),
        args([
            "inspect",
            "--size",
            "20x3",
            "--idle",
            "500",
            "--timeout",
            "1",
            &emit,
            "--loop",
            "x",
            "--sleep",
            "10ms"
        ])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(0), "{}", t.screen());
    let elapsed = started.elapsed();
    let s = t.screen();
    assert!(
        s.contains("--- still running at the deadline (killed on exit) ---"),
        "{s}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(800),
        "returned after {elapsed:?}: the 1s deadline was not waited"
    );
    Ok(())
}

/// A child that closes its terminal but keeps running is not an exited
/// child: the reap that answers "exited" never comes, so the trailer must
/// say still running (#374). The reap grace a genuinely exited child is
/// given must not mislabel this one.
///
/// On Linux the EOF ends the wait: closing the last descriptor on the
/// terminal is one, at once. On macOS no EOF comes while the child lives —
/// the terminal is still its controlling terminal — and a child that never
/// printed starts no silence window, so the deadline ends it, and says so.
#[test]
#[cfg_attr(
    windows,
    ignore = "on Windows a program cannot close its terminal and go on"
)]
fn inspect_reports_still_running_when_the_child_closes_its_terminal() -> termlens::Result<()> {
    use std::process::Command;
    // The short deadline goes where it must expire, and only there
    // (CONTRIBUTING §3).
    let (timeout, trailer) = if cfg!(target_os = "macos") {
        (
            "2",
            "--- still running at the deadline (killed on exit) ---",
        )
    } else {
        ("30", "--- still running (killed on exit) ---")
    };
    let bin = env!("CARGO_BIN_EXE_termlens");
    let started = std::time::Instant::now();
    let out = Command::new(bin)
        .args([
            "inspect",
            "--size",
            "20x3",
            "--timeout",
            timeout,
            "sh",
            "-c",
            "exec 0<&- 1>&- 2>&-; exec sleep 30",
        ])
        .output()?;
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8(out.stderr).expect("utf-8");
    assert_eq!(stderr.trim_end(), trailer, "{stderr:?}");
    // On Linux it returned on the EOF, not the 30s deadline: the reap grace
    // is the only wait left, and the ceiling is generous for the spawn.
    if !cfg!(target_os = "macos") {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "returned after {:?}: the EOF did not end the wait",
            started.elapsed()
        );
    }
    Ok(())
}

/// A stderr that refuses every write, `2>/dev/full`, made `eprintln!`
/// panic with exit 101 (#594). The closed-pipe case is in
/// `closed_stderr.rs`, a binary of its own.
#[cfg(target_os = "linux")]
#[test]
fn a_full_stderr_is_exit_two_not_a_panic() -> termlens::Result<()> {
    use std::process::{Command, Stdio};
    let bin = env!("CARGO_BIN_EXE_termlens");
    for args in [&["inspect", "sh", "-c", "echo hi"][..], &["--bogus"][..]] {
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full")?;
        let out = Command::new(bin)
            .args(args)
            .stdout(Stdio::null())
            .stderr(full)
            .output()?;
        assert_eq!(out.status.code(), Some(2), "termlens {args:?}: {out:?}");
    }
    Ok(())
}

/// `std::env::args` panics on an argument that is not UTF-8 (#594).
/// termlens's own arguments must be UTF-8 and are refused with exit 2;
/// the program inspect runs gets its arguments untouched.
#[cfg(unix)]
#[test]
fn a_non_utf8_argument_is_refused_or_passed_through_not_a_panic() -> termlens::Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    let cafe = OsStr::from_bytes(b"caf\xe9");

    for args in [
        vec![OsStr::new("diff"), cafe, OsStr::new("b.snap")],
        vec![OsStr::new("render"), OsStr::new("--text"), cafe],
        vec![
            OsStr::new("inspect"),
            OsStr::new("--size"),
            cafe,
            OsStr::new("true"),
        ],
        vec![cafe],
    ] {
        let out = Command::new(bin).args(&args).output()?;
        assert_eq!(out.status.code(), Some(2), "termlens {args:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("is not valid UTF-8"),
            "termlens {args:?}: {stderr}"
        );
    }

    // The program's own argument is not termlens's business.
    let out = Command::new(bin)
        .args([
            OsStr::new("inspect"),
            OsStr::new("--size"),
            OsStr::new("20x3"),
        ])
        .args([OsStr::new("true"), cafe])
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--- exited: "), "{stderr}");
    Ok(())
}

/// `Instant::now() + timeout` overflowed for a huge --timeout and panicked
/// after the program had been spawned (#594). It is refused up front, by name.
#[test]
fn an_unrepresentable_timeout_is_refused_by_name() -> termlens::Result<()> {
    use std::process::Command;
    let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["inspect", "--timeout", "18446744073709551615", "true"])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with("termlens: bad --timeout \"18446744073709551615\""),
        "{stderr}"
    );
    Ok(())
}

/// `--out ""` is the separate-argument spelling of `--out=` (#451): an unset
/// variable in `--out "$DEST"`. It names the flag too, rather than printing
/// the filesystem's complaint about an empty path (#594).
#[test]
fn render_empty_separate_out_value_names_the_flag() -> termlens::Result<()> {
    use std::process::Command;
    let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--text", "--out", "", &data("before.snap")])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr, "termlens: --out needs a PATH argument\n");
    Ok(())
}

/// `inspect` takes the library's errors as outcomes — a program that exits
/// without painting is `Eof`, one still running at the deadline `Timeout` —
/// and the library writes every such error to `TERMLENS_ARTIFACT_DIR`. A
/// run that ended normally left "failing test" screens there (#596). A
/// program that inherits the environment is still handed the variable.
#[test]
fn inspect_leaves_the_artifact_dir_alone_on_a_normal_run() {
    use std::process::Command;
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("inspect-artifacts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("an artifact directory");
    let emit = emit();
    let inspect = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(args)
            .env("TERMLENS_ARTIFACT_DIR", &dir)
            .output()
            .expect("termlens runs")
    };
    for args in [
        &["inspect", &emit, "--exit", "0"][..],
        &["inspect", "--timeout", "1", &emit, "hi", "--sleep", "30s"][..],
    ] {
        let out = inspect(args);
        assert_eq!(out.status.code(), Some(0), "termlens {args:?}: {out:?}");
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("the directory is readable")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert!(left.is_empty(), "termlens {args:?} left {left:?}");
    }
    // Wide enough that the whole path is one row.
    let out = inspect(&[
        "inspect",
        "--size",
        "500x3",
        "--inherit-env",
        &emit,
        "--env",
        "TERMLENS_ARTIFACT_DIR",
    ]);
    let shown = String::from_utf8_lossy(&out.stdout);
    let name = dir
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    assert!(shown.contains(&name), "the program saw: {shown}");
}

/// `--` ends the options of `render` and `diff` as it does `inspect`'s
/// (#650), so a file whose name begins with `-` can be named; a `-` after
/// it is still standard input. Without it the same name is an option.
#[test]
fn render_and_diff_double_dash_ends_the_options() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("termlens-double-dash-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    std::fs::copy(data("before.snap"), dir.join("-x.snap")).expect("a dash-named copy");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("termlens runs")
    };
    let expected = run(&["render", "--text", &data("before.snap")]);
    assert_eq!(expected.status.code(), Some(0), "{expected:?}");

    let out = run(&["render", "--text", "--", "-x.snap"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(out.stdout, expected.stdout);
    // Options before `--` still count, and nothing after it is one.
    let out = run(&["render", "--out", "x.txt", "--text", "--", "-x.snap"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(std::fs::read(dir.join("x.txt")).unwrap(), expected.stdout);
    let out = run(&["render", "--", "--text", "-x.snap"]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "`--text` after `--` is a file: {out:?}"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("Usage: termlens render"));

    let out = run(&["diff", "--", "-x.snap", "-x.snap"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(out.stdout, b"no difference\n");
    let out = run(&[
        "diff",
        "--color",
        "never",
        "--",
        "-x.snap",
        &data("after.snap.new"),
    ]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");

    let without = run(&["render", "--text", "-x.snap"]);
    assert_eq!(without.status.code(), Some(2), "{without:?}");
    assert!(
        String::from_utf8_lossy(&without.stderr).contains(r#"unknown option "-x.snap""#),
        "{without:?}"
    );
    let without = run(&["diff", "-x.snap", "-x.snap"]);
    assert!(
        String::from_utf8_lossy(&without.stderr).contains(r#"unknown option "-x.snap""#),
        "{without:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // `-` after `--` is standard input, in both commands.
    let before = std::fs::read_to_string(data("before.snap")).unwrap();
    let piped = with_stdin(&["render", "--text", "--", "-"], &before);
    assert_eq!(piped.status.code(), Some(0), "{piped:?}");
    assert_eq!(piped.stdout, expected.stdout);
    let piped = with_stdin(&["diff", "--", &data("before.snap"), "-"], &before);
    assert_eq!(piped.status.code(), Some(0), "{piped:?}");
}

/// `diff missing.snap -` reports the missing file without reading standard
/// input first (#651). Under a PTY stdin never ends, so a `diff` that read
/// it before looking at the left operand would never exit, and the wait
/// below would time out.
#[test]
fn diff_reports_an_unreadable_left_operand_before_reading_stdin() -> termlens::Result<()> {
    let mut t = termlens::bin!(
        "termlens",
        size(200, 10),
        args(["diff", &data("missing.snap"), "-"])
    )?;
    assert_eq!(t.wait_exit()?.code(), Some(2), "{}", t.screen());
    assert!(
        t.screen().contains("termlens: ") && t.screen().contains("missing.snap"),
        "{}",
        t.screen()
    );
    Ok(())
}

/// The mirror of #651: `diff - missing.snap` reports the right operand
/// without reading standard input first (#715). With `-` on the left, stdin
/// was read to its end before the right operand was opened. Under a PTY
/// stdin never ends, so each wait below would time out.
///
/// Opening the operand is not enough. A directory opens and then fails its
/// first read, and a file past the size bound is refused by its length, so
/// each is found only once the operand is measured as well.
#[test]
fn diff_reports_an_unreadable_right_operand_before_reading_stdin() -> termlens::Result<()> {
    let dir = std::env::temp_dir().join(format!("termlens-diff-right-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let big = dir.join("big.snap");
    std::fs::File::create(&big)
        .and_then(|file| file.set_len((1 << 30) + 1))
        .expect("a sparse file one byte past the bound");
    let name = dir.file_name().unwrap().to_str().unwrap();
    for (operand, named) in [
        (data("missing.snap"), "missing.snap"),
        (dir.to_str().unwrap().to_owned(), name),
        (big.to_str().unwrap().to_owned(), "larger than 1 GiB"),
    ] {
        // Wide, so the path in the diagnostic is not wrapped across two rows.
        let mut t = termlens::bin!("termlens", size(200, 10), args(["diff", "-", &operand]))?;
        assert_eq!(t.wait_exit()?.code(), Some(2), "{operand}: {}", t.screen());
        assert!(
            t.screen().contains("termlens: ") && t.screen().contains(named),
            "{operand}: {}",
            t.screen()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Every rendering of `diff` ends in exactly one newline (#652). The plain
/// one already ends its last line, and a second newline was printed after
/// it; "no difference" and the coloured rendering do not, and need one.
/// One unchanged row is "1 row".
#[test]
fn diff_output_ends_with_exactly_one_newline() {
    let dir = std::env::temp_dir().join(format!("termlens-diff-newline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let a = dir.join("a.snap");
    let b = dir.join("b.snap");
    std::fs::write(&a, "size: 2x2  cursor: 0,0\nab\ncd\n").unwrap();
    std::fs::write(&b, "size: 2x2  cursor: 0,0\nab\ncX\n").unwrap();
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());

    let plain = with_stdin(&["diff", "--color", "never", a, b], "");
    assert_eq!(plain.status.code(), Some(1), "{plain:?}");
    let stdout = String::from_utf8(plain.stdout).unwrap();
    assert!(
        stdout.ends_with("\n… 1 row unchanged\n"),
        "one newline, after a count that agrees with its number: {stdout:?}"
    );

    let before = data("before.snap");
    let after = data("after.snap.new");
    for args in [
        ["diff", "--color", "never", &before, &after],
        ["diff", "--color", "always", &before, &after],
        ["diff", "--color", "never", &before, &before],
        ["diff", "--color", "always", &before, &before],
    ] {
        let out = with_stdin(&args, "");
        assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            stdout.ends_with('\n') && !stdout.ends_with("\n\n"),
            "{args:?} ends in exactly one newline: {stdout:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `diff` and `render` refuse an input in the text format past their 1 GiB
/// bound (#653). A regular file says how long it is, so a sparse one past
/// the bound — no disk, no memory — is refused once its first bytes say it
/// is not JSON, before the rest is read. JSON has no such bound (#777).
#[test]
fn render_and_diff_refuse_a_file_past_the_size_bound() {
    let dir = std::env::temp_dir().join(format!("termlens-size-bound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let big = dir.join("big.snap");
    std::fs::File::create(&big)
        .and_then(|file| file.set_len((1 << 30) + 1))
        .expect("a sparse file one byte past the bound");
    let big = big.to_str().unwrap();
    let before = data("before.snap");
    for args in [
        &["render", "--text", big][..],
        &["diff", big, &before][..],
        &["diff", &before, big][..],
    ] {
        let out = with_stdin(args, "");
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr,
            format!("termlens: {big}: larger than 1 GiB, which no screen in the text format is\n"),
            "{args:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stream says nothing about its length, so the read itself is bounded
/// (#653): `/dev/zero`, as a file operand and as standard input, is refused
/// once a byte past 1 GiB has arrived. The child runs under a 1.25 GiB
/// address-space cap, so the read must stop at the bound and must not
/// reserve the 2 GiB a doubling buffer would for the extra byte; an
/// unbounded read fails the assertion with "out of memory" instead of
/// taking the machine's memory.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_and_diff_refuse_a_stream_past_the_size_bound() {
    use std::process::{Command, Stdio};
    let capped = |args: &[&str], stdin: Stdio| {
        Command::new("sh")
            .arg("-c")
            .arg(r#"ulimit -v 1310720 && exec "$0" "$@""#)
            .arg(env!("CARGO_BIN_EXE_termlens"))
            .args(args)
            .stdin(stdin)
            .output()
            .expect("sh runs")
    };
    let zero = || Stdio::from(std::fs::File::open("/dev/zero").expect("/dev/zero"));
    for (args, stdin, name) in [
        (
            &["render", "--text", "/dev/zero"][..],
            Stdio::null(),
            "/dev/zero",
        ),
        (&["render", "--text", "-"][..], zero(), "<stdin>"),
        (&["diff", "-", &data("before.snap")][..], zero(), "<stdin>"),
    ] {
        let out = capped(args, stdin);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("termlens: {name}: larger than 1 GiB, which no screen in the text format is\n"),
            "{args:?}"
        );
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
}

/// The JSON reader bounds what it builds by what the file declares, not by
/// the file's length (#713): a 1x1 screen whose `cells` holds millions of
/// empty rows took a vector per row before the shape was checked, about
/// eight bytes of memory per byte of file, and aborted under a cap. 30 MB
/// of `[]` cost some 240 MB that way; under a 160 MiB address-space cap the
/// reader now refuses the second row, with exit 2 and the reason, in memory
/// the declared 1x1 sets.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_refuses_json_rows_past_the_header_without_building_them() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"ulimit -v 163840 && exec "$0" "$@""#)
        .arg(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--text", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sh runs");
    let mut stdin = child.stdin.take().expect("a stdin pipe");
    let writer = std::thread::spawn(move || {
        let head =
            r#"{"format":1,"cols":1,"rows":1,"cursor":{"row":0,"col":0,"visible":true},"cells":["#;
        let chunk = "[],".repeat(1_000_000);
        // A refusal before the end of the input closes the pipe; that is a
        // result, not a failure of the writer.
        let _ = stdin.write_all(head.as_bytes());
        for _ in 0..10 {
            let _ = stdin.write_all(chunk.as_bytes());
        }
        let _ = stdin.write_all(br#"[]],"state":{}}"#);
    });
    let out = child.wait_with_output().expect("termlens runs");
    writer.join().expect("the writer thread");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with(
            "termlens: <stdin>: not a termlens Screen: a 1x1 screen has 1 row of cells, and this one has more"
        ),
        "{stderr}"
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// The state is held to what it declares as the grid is (#778). History
/// has no bound on its rows — `scrollback(n)` takes any `n` — so it is
/// bounded a row at a time, the empty row shared, and room the allocator
/// refuses is exit 2 with the reason rather than an abort. The derive took
/// about fifty bytes of memory a row: ten million empty rows, 30 MB of
/// `"",` or `[],`, aborted under a 160 MiB address-space cap. So did ten
/// million rows of `"a"` after the empty row was shared, each row its own
/// allocation still; and once each asked first, the refusal's own error
/// found no room left to be built in, a few dozen bytes a row having taken
/// it all, until room was held back for it.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_refuses_history_it_has_no_room_for_with_exit_two() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let screen = Screen::parse("size: 1x1  cursor: 0,0\nx").expect("a 1x1 screen");
    let json = serde_json::to_string(&screen).expect("serialize");
    for (field, empty, what) in [
        ("scrollback", "\"\"", "rows of history"),
        ("scrollback_cells", "[]", "rows of styled history"),
        ("scrollback", "\"a\"", "scrollback row "),
    ] {
        let written = json
            .find(&format!("\"{field}\":"))
            .expect("the field is written");
        let value = written + field.len() + 3;
        let end = value + json[value..].find([',', '}']).expect("the value ends");
        let (head, tail) = (
            format!("{}[", &json[..value]),
            format!("{empty}]{}", &json[end..]),
        );
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(r#"ulimit -v 163840 && exec "$0" "$@""#)
            .arg(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("sh runs");
        let mut stdin = child.stdin.take().expect("a stdin pipe");
        let writer = std::thread::spawn(move || {
            let chunk = format!("{empty},").repeat(1_000_000);
            // A refusal before the end of the input closes the pipe; that
            // is a result, not a failure of the writer.
            let _ = stdin.write_all(head.as_bytes());
            for _ in 0..10 {
                let _ = stdin.write_all(chunk.as_bytes());
            }
            let _ = stdin.write_all(tail.as_bytes());
        });
        let out = child.wait_with_output().expect("termlens runs");
        writer.join().expect("the writer thread");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.starts_with(
                "termlens: <stdin>: not a termlens Screen: the allocator refused the room for "
            ) && stderr.contains(what),
            "{field}: {stderr}"
        );
        assert_eq!(out.status.code(), Some(2), "{field}: {out:?}");
    }
}

/// Every row of history asks for its room before it takes it, not only the
/// list of rows (#778): a row's text, a row's cells and each cell's
/// contents are refused with exit 2 and the reason. Only the empty row was
/// shared and the list asked first, so a history of rows that held
/// anything was allocated a row at a time as the derive allocated it, and
/// aborted `render` under an address-space cap with exit 134. The rows are
/// the widest the reader takes, so the rows and not the list run into the
/// cap, and they are written until `render` stops reading.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_refuses_history_rows_it_has_no_room_for_with_exit_two() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let screen = Screen::parse("size: 1x1  cursor: 0,0\nx").expect("a 1x1 screen");
    let json = serde_json::to_string(&screen).expect("serialize");
    let cell = serde_json::to_value(&screen).expect("a value")["cells"][0][0].to_string();
    for (field, row) in [
        ("scrollback", format!("\"{}\"", "a".repeat(22_000))),
        (
            "scrollback_cells",
            format!("[{}]", vec![cell; 1000].join(",")),
        ),
    ] {
        let written = json
            .find(&format!("\"{field}\":"))
            .expect("the field is written");
        let value = written + field.len() + 3;
        let end = value + json[value..].find([',', '}']).expect("the value ends");
        let (head, tail) = (
            format!("{}[{row}", &json[..value]),
            format!("]{}", &json[end..]),
        );
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(r#"ulimit -v 32768 && exec "$0" "$@""#)
            .arg(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("sh runs");
        let mut stdin = child.stdin.take().expect("a stdin pipe");
        let writer = std::thread::spawn(move || {
            // Far past the cap, and stopped by the refusal, which closes
            // the pipe: that is a result, not a failure of the writer.
            let more = format!(",{row}");
            let wrote = stdin.write_all(head.as_bytes()).is_ok()
                && (0..2_000).all(|_| stdin.write_all(more.as_bytes()).is_ok());
            if wrote {
                let _ = stdin.write_all(tail.as_bytes());
            }
        });
        let out = child.wait_with_output().expect("termlens runs");
        writer.join().expect("the writer thread");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.starts_with(
                "termlens: <stdin>: not a termlens Screen: the allocator refused the room for "
            ),
            "{field}: {stderr}"
        );
        assert_eq!(out.status.code(), Some(2), "{field}: {out:?}");
    }
}

/// A cell's contents asks for its room too (#778), wherever the cell is: a
/// history holds a cell for every column of every row it declares. The
/// grid shows it alone, since a history cell past the 22 bytes a terminal
/// keeps is refused for that as soon as it is read, and a grid cell is not
/// held to them until the grid is read: a 1000-column row of 64 KiB cells
/// runs into the cap a cell at a time, and aborted `render` with exit 134
/// when the contents were allocated as the derive allocated them.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_refuses_a_cell_it_has_no_room_for_with_exit_two() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let screen = Screen::parse("size: 1000x1  cursor: 0,0\nx").expect("a 1000x1 screen");
    let json = serde_json::to_string(&screen).expect("serialize");
    let cells = json.find("\"cells\":[[").expect("the grid is written") + 10;
    let head = json[..cells].to_owned();
    let cell = serde_json::to_value(&screen).expect("a value")["cells"][0][0].clone();
    let mut big = cell;
    big["contents"] = serde_json::Value::String("\u{e9}".repeat(32 * 1024));
    let big = big.to_string();
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"ulimit -v 32768 && exec "$0" "$@""#)
        .arg(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--text", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sh runs");
    let mut stdin = child.stdin.take().expect("a stdin pipe");
    let writer = std::thread::spawn(move || {
        // The refusal closes the pipe before the row ends: a result, not a
        // failure of the writer.
        let _ = stdin.write_all(head.as_bytes());
        for col in 0..1000 {
            let comma = if col == 0 { "" } else { "," };
            if stdin.write_all(format!("{comma}{big}").as_bytes()).is_err() {
                return;
            }
        }
        let _ = stdin.write_all(b"]]}");
    });
    let out = child.wait_with_output().expect("termlens runs");
    writer.join().expect("the writer thread");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.starts_with(
            "termlens: <stdin>: not a termlens Screen: the allocator refused the room for a \
             cell's 65536 bytes"
        ),
        "{stderr}"
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// JSON is parsed as it arrives, not read whole first (#777). A screen with
/// 1000 rows of styled history on 80 columns is 35 MB of the pretty JSON
/// `render --json` writes and about 4 MB once read, and it renders under a
/// 24 MiB address-space cap, where reading the input before parsing it
/// needed the 35 MB. That is what reads back the JSON termlens writes past
/// any fixed bound: 50,000 such rows on 120x40 are 1.25 GiB compact, which
/// the 1 GiB bound refused.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_reads_json_as_it_arrives() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let screen = Screen::parse("size: 80x2  cursor: 1,0\nthe last row of the grid").unwrap();
    let mut document = serde_json::to_value(&screen).unwrap();
    let row = document["cells"][0].clone();
    document["state"]["scrollback"] = serde_json::json!(vec!["the last row of the grid"; 1000]);
    document["state"]["scrollback_cells"] = serde_json::json!(vec![row; 1000]);
    let json = serde_json::to_string_pretty(&document).unwrap();
    assert!(json.len() > 32 << 20, "{} bytes", json.len());

    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"ulimit -v 24576 && exec "$0" "$@""#)
        .arg(env!("CARGO_BIN_EXE_termlens"))
        .args(["render", "--text", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sh runs");
    let mut stdin = child.stdin.take().expect("a stdin pipe");
    // A refusal before the end of the input closes the pipe; that is a
    // result, not a failure of the writer.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(json.as_bytes());
    });
    let out = child.wait_with_output().expect("termlens runs");
    writer.join().expect("the writer thread");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{}\n", screen.with_styles())
    );
}

/// The text reader walks the lines after the grid rather than gathering
/// them (#779): a 1x1 screen followed by 8 MB of blank lines, with or
/// without a `styles:` line in front of them, kept a 16-byte pointer for
/// every line, 128 MiB, and aborted `render` under a 96 MiB cap. It now
/// renders there, in the memory the input and the declared 1x1 take.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "`ulimit -v` caps the child's address space only on Linux"
)]
fn render_walks_the_lines_after_the_grid() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for head in [
        "size: 1x1  cursor: 0,0\nx\n",
        "size: 1x1  cursor: 0,0\nx\n\nstyles:\n",
    ] {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(r#"ulimit -v 98304 && exec "$0" "$@""#)
            .arg(env!("CARGO_BIN_EXE_termlens"))
            .args(["render", "--text", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("sh runs");
        let mut stdin = child.stdin.take().expect("a stdin pipe");
        let writer = std::thread::spawn(move || {
            let blank = vec![b'\n'; 1 << 20];
            // A refusal before the end of the input closes the pipe; that
            // is a result, not a failure of the writer.
            let _ = stdin.write_all(head.as_bytes());
            for _ in 0..8 {
                let _ = stdin.write_all(&blank);
            }
        });
        let out = child.wait_with_output().expect("termlens runs");
        writer.join().expect("the writer thread");
        assert_eq!(out.status.code(), Some(0), "{head:?}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "size: 1x1  cursor: 0,0\nx\n\nstyles:\n(none)\n",
            "{head:?}"
        );
    }
}

/// Neither what a saved screen holds nor what a file is called reaches the
/// terminal of whoever reads it as an escape, in an error message no more
/// than in a rendering (#582).
#[test]
fn no_message_carries_an_escape_from_a_file_or_its_name() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("escapes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = with_stdin(
        &["render", "--json", "-"],
        std::fs::read(data("before.snap")).unwrap(),
    );
    let good = String::from_utf8(good.stdout).unwrap();
    assert!(good.contains(r#""fg": "default""#), "{good:.300}");
    let bad = good.replacen(
        r#""fg": "default""#,
        r#""fg": "\u001b]0;not the title\u0007""#,
        1,
    );
    let screen = dir.join("screen.json");
    std::fs::write(&screen, bad).unwrap();
    let mut files = vec![screen];
    if cfg!(unix) {
        files.push(dir.join("missing \x1b[2J.snap"));
        files.push(dir.join("missing\ntermlens: forged.snap"));
    }
    let before = data("before.snap");
    let mut runs = Vec::new();
    for file in &files {
        let file = file.to_str().unwrap();
        runs.push(vec!["render", "--text", file]);
        runs.push(vec!["diff", file, &before]);
    }
    if cfg!(unix) {
        runs.push(vec!["inspect", "/missing \x1b[2J"]);
    }
    for args in runs {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args(&args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr:?}");
        assert!(
            !stderr.trim_end_matches('\n').contains(char::is_control),
            "{args:?}: {stderr:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every help text says first what the command does, shows an example, and
/// fits a terminal of 80x24, so that no line breaks and the first ones don't
/// scroll away (#1027).
#[test]
fn every_help_text_fits_80_columns_and_24_lines() -> termlens::Result<()> {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_termlens");
    for args in [
        &["--help"][..],
        &["inspect", "--help"],
        &["diff", "--help"],
        &["render", "--help"],
    ] {
        let out = Command::new(bin).args(args).output()?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let help = String::from_utf8_lossy(&out.stdout);
        let first = help.lines().next().unwrap_or_default();
        assert!(
            !first.to_lowercase().starts_with("usage") && help.contains("\nUsage:"),
            "{args:?} begins with {first:?}"
        );
        assert!(
            help.contains("\nExample"),
            "{args:?} has no example:\n{help}"
        );
        assert!(
            help.lines().count() <= 24,
            "{args:?} has {} lines:\n{help}",
            help.lines().count()
        );
        for line in help.lines() {
            assert!(
                line.chars().count() <= 80,
                "{args:?}: {} columns: {line}",
                line.chars().count()
            );
        }
    }
    Ok(())
}

/// The command's page. A checkout on Windows may have given it CRLF lines.
fn the_page() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
        .expect("the page is there")
        .replace("\r\n", "\n")
}

/// The page has a table of options for each command. It lists what the help
/// of that command lists, in the same words and with the same defaults, and
/// together they name every option that the program's parser knows (#1027).
#[test]
fn the_page_lists_every_option_that_the_program_knows() -> termlens::Result<()> {
    use std::collections::BTreeSet;
    use std::process::Command;

    // The number in parentheses at the end: `300` in `counts as drawn (300)`.
    fn default(what: &str) -> Option<&str> {
        let (_, value) = what.trim_end().strip_suffix(')')?.rsplit_once('(')?;
        value
            .starts_with(|c: char| c.is_ascii_digit())
            .then_some(value)
    }

    let page = the_page();
    let mut documented = BTreeSet::new();
    for command in ["inspect", "diff", "render"] {
        let out = Command::new(env!("CARGO_BIN_EXE_termlens"))
            .args([command, "--help"])
            .output()?;
        let help = String::from_utf8_lossy(&out.stdout);
        let in_the_help: Vec<_> = help
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with("--"))
            .filter_map(|line| line.split_once("  "))
            .map(|(option, what)| (option, default(what)))
            .collect();
        let (_, table) = page
            .split_once(&format!("| `{command}` | What it does |\n|---|---|\n"))
            .unwrap_or_else(|| panic!("the page has no table for {command}"));
        let on_the_page: Vec<_> = table
            .lines()
            .map_while(|row| {
                row.strip_prefix("| `")?
                    .strip_suffix(" |")?
                    .split_once("` | ")
            })
            .map(|(option, what)| (option, default(what)))
            .collect();
        assert_eq!(on_the_page, in_the_help, "{command}: page, then help");
        let names = on_the_page
            .iter()
            .filter_map(|(option, _)| option.split(' ').next());
        documented.extend(names.map(str::to_owned));
    }
    for everywhere in ["--help", "--version"] {
        assert!(page.contains(&format!("`{everywhere}` | ")), "{everywhere}");
        documented.insert(everywhere.to_owned());
    }

    // Every string literal in the program that is an option and nothing else.
    let source = include_str!("../src/main.rs");
    let program = source.split("\n#[cfg(test)]").next().expect("the program");
    let mut known: BTreeSet<String> = program
        .split('"')
        .filter(|literal| literal.starts_with("--"))
        .filter(|literal| literal.chars().all(|c| c == '-' || c.is_ascii_lowercase()))
        .map(str::to_owned)
        .collect();
    known.insert("--".to_owned());
    assert_eq!(documented, known, "page, then program");
    Ok(())
}

/// The page's examples print what the page shows, seen as its reader sees
/// them: in a terminal, where `inspect` leaves the list of styles out. The
/// colours that `diff` uses there are switched off, as a page cannot show
/// them (#1027).
#[cfg(unix)]
#[test]
fn the_pages_examples_print_what_the_page_shows() -> termlens::Result<()> {
    // The page's program. The shell writes it, and not this process: a file
    // that a fork of this process still holds open for writing cannot be run.
    const TODO: &str = r#"cat > todo.sh <<'END'
#!/bin/sh
printf '\033[?1049h\033[1mtodo\033[0m   2 open\n\n  Alpha\n\033[7m> %-6s\033[0m\n\nq quits' "${1:-Beta}"
read -r _
END
chmod +x todo.sh"#;
    let page = the_page();
    let mut script = vec![TODO];
    let mut shown = Vec::new();
    let mut commands = 0;
    for example in page.split("```console\n").skip(1) {
        let example = example.split("```").next().expect("the block");
        let mut command = false;
        for line in example.lines() {
            if let Some(begun) = line.strip_prefix("$ ") {
                commands += 1;
                command = true;
                script.push(begun);
            } else if command {
                script.push(line);
            } else {
                shown.push(line);
            }
            // A command goes on behind a backslash.
            command &= line.ends_with('\\');
        }
    }
    assert_eq!(commands, 6, "the commands of four examples: {script:?}");

    let dir = scratch("page-examples");
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_termlens"));
    let mut path = vec![bin.parent().expect("a directory").to_owned()];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).expect("a PATH");
    let mut t = termlens::Terminal::builder()
        .size(100, 60)
        .timeout(std::time::Duration::from_secs(60))
        .current_dir(&dir)
        .env("PATH", path)
        .env("NO_COLOR", "1")
        .args(["-c", &script.join("\n")])
        .spawn("sh")?;
    t.wait_exit()?;
    let text = t.screen().text();
    let seen: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
    assert_eq!(seen.join("\n"), shown.join("\n"), "terminal, then page");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
