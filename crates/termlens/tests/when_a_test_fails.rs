//! Holds `docs/WHEN-A-TEST-FAILS.md` to what termlens prints (#1021). Every
//! row of its tables is named word for word here, beside the failure it is
//! about, and what it quotes has to be what the error says.

#![cfg(feature = "insta")]

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use termlens::{Screen, Terminal};

mod common;
use common::page::{assert_reads, Table};

const PAGE: &str = "docs/WHEN-A-TEST-FAILS.md";

/// How long the waits here are given that are meant to fail.
const SOON: Duration = Duration::from_millis(300);

fn builder() -> termlens::TerminalBuilder {
    Terminal::builder()
        .size(40, 5)
        .timeout(Duration::from_secs(30))
}

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(builder(), steps)
}

/// A program that has written `up` and then `more`, at once: where the one
/// has come, so has the other.
fn up(more: &str) -> termlens::Result<Terminal> {
    let mut t = emit(&["--raw", &format!("up{more}"), "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    Ok(t)
}

fn sh(script: &str) -> termlens::Result<Terminal> {
    builder().args(["-c", script]).spawn("sh")
}

/// The next row, which begins with `cell`: its failure is `outcome`, and it
/// reads like the cell. The time, the signal and the program of the page are
/// examples.
#[track_caller]
fn row<T: std::fmt::Debug>(table: &mut Table, cell: &str, outcome: termlens::Result<T>) {
    let named = table.next();
    assert_eq!(named[0], cell, "{PAGE}: another row");
    // macOS has the number of a signal behind its name.
    let error = outcome.expect_err(cell).to_string();
    let error = error.replace("Terminated: 15", "Terminated");
    let cell = cell
        .replace("after 5s", "after 300ms")
        .replace("Segmentation fault", "Terminated")
        .replace("/bin/zsh", "/no/such/shell")
        .replace("`myapp`", "`…`");
    assert_reads(&cell, &error);
}

/// The next row, which begins with `cell` and is about a failure that cannot
/// be brought about here. So the text is held to the place that it comes from.
#[track_caller]
fn row_of_source(table: &mut Table, cell: &str, file: &str, says: &str) {
    assert_eq!(table.next()[0], cell, "{PAGE}: another row");
    let source = common::page::read(&format!("crates/termlens/src/{file}"));
    // A text goes on in the next line behind a backslash.
    let source: Vec<&str> = source.split("\\\n").map(str::trim_start).collect();
    assert!(
        source.concat().contains(says),
        "{file} no longer says {says:?}"
    );
}

#[test]
#[cfg_attr(
    windows,
    ignore = "Windows does not say how much typed input was left unread"
)]
fn the_time_ran_out() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### The time ran out");

    let mut t = up("")?;
    row(
        &mut table,
        "``timed out after 5s: the condition of `wait_until` never became true``",
        t.wait_until_for(|s| s.contains("Up"), SOON),
    );
    row(
        &mut table,
        "``timed out after 5s while waiting for `myapp` to exit``",
        t.wait_exit_for(SOON),
    );

    let mut t = sh("seq 16; read _")?;
    t.wait_until(|s| s.contains("16"))?;
    row(
        &mut table,
        "`… — note: 12 rows have scrolled off the top …`",
        t.wait_until_for(|s| s.contains("\n3\n"), SOON),
    );
    assert!(t.screen().full_text().contains("\n3\n"));

    let mut t = up(r"\e[?u")?;
    row(
        &mut table,
        "`… — note: the application queried the terminal (^[[?u) and received no answer …`",
        t.wait_until_for(|_| false, SOON),
    );

    let mut t = up(r"\e[?4m")?;
    row(
        &mut table,
        "``… — note: the last thing the application wrote was `^[[?4m`, which termlens does \
         not carry out …``",
        t.wait_until_for(|_| false, SOON),
    );

    let mut t = sh("echo up; sleep 60")?;
    t.wait_until(|s| s.contains("up"))?;
    t.send_str("jj\n")?;
    row(
        &mut table,
        "`… — note: the application left 3 bytes of input unread`",
        t.wait_until_for(|_| false, SOON),
    );

    row(
        &mut table,
        "`… — the program has drawn nothing since it was started`",
        builder().spawn("cat")?.snapshot_after_for(|_| true, SOON),
    );

    // It counts as fast as it can, and never sleeps. Where the machine stands
    // still for 100 ms so does the picture, and the snapshot is taken with
    // good reason. Then another one is asked for.
    let mut t = sh("n=0; while n=$((n + 1)); do printf \"\\r$n\"; done")?;
    t.wait_until(|s| s.contains("1"))?;
    let moving = (0..100).find_map(|_| t.snapshot_after_for(|_| true, SOON).err());
    row(
        &mut table,
        "`timed out after … while waiting for the screen to hold still for 100ms`",
        moving.map_or(Ok(()), Err),
    );

    let mut t = up("")?;
    row(
        &mut table,
        "`… — no output has been read since the resize …`",
        t.resize_and_wait_for(60, 10, |_| true, SOON),
    );
    row(
        &mut table,
        "`… but the application never emitted a DEC 2026 synchronized update …`",
        t.wait_frame_for(|_| true, SOON),
    );
    table.end();
    Ok(())
}

#[test]
#[cfg(unix)] // Windows has no signals.
fn the_program_had_ended() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### The program had ended");

    let mut t = emit(&["bye", "--exit", "1"])?;
    row(
        &mut table,
        "``terminal closed (EOF) before the condition of `wait_until` became true — the \
         program has ended: exit code 1``",
        t.wait_until(|s| s.contains("Bye")),
    );

    // Not by a crash, which would leave a report on the machine.
    let mut t = up("")?;
    t.signal(termlens::Signal::Term)?;
    row(
        &mut table,
        "`… — the program has ended: killed by signal: Segmentation fault`",
        t.wait_until(|_| false),
    );

    let mut t = emit(&["bye", "--exit", "7"])?;
    t.wait_until(|_| false).expect_err("it ends");
    row(
        &mut table,
        "``failed to send Char('x') to `myapp`: the program has ended: exit code 7``",
        t.send(termlens::Key::Char('x')),
    );
    table.end();
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "Windows takes typed input in whether or not the program reads it"
)]
fn a_key_or_a_click_did_not_arrive() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### A key or a click did not arrive");
    row(
        &mut table,
        "`input not receivable: the application has not enabled mouse tracking …`",
        up("")?.click(1, 1),
    );
    row(
        &mut table,
        "`input not receivable: mouse at (50, 2) is outside the 40x5 grid …`",
        up(r"\e[?1000h")?.click(50, 2),
    );

    let mut t = builder()
        .timeout(SOON)
        .args(["-c", "stty raw; echo up; sleep 60"])
        .spawn("sh")?;
    t.wait_until_for(|s| s.contains("up"), Duration::from_secs(30))?;
    let line = "x".repeat(4096);
    let full = (0..200).find_map(|_| t.send_str(&line).err());
    row(
        &mut table,
        "``failed to send literal text to `myapp`: the application is not reading its input …``",
        full.map_or(Ok(()), Err),
    );
    table.end();
    Ok(())
}

#[test]
fn the_program_did_not_start() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### The program did not start");
    row(
        &mut table,
        "``failed to spawn `myapp`: there is no program `myapp` on PATH …``",
        builder().spawn("termlens-has-no-such-program"),
    );
    row(
        &mut table,
        "`failed to spawn …: cannot execute …: No such file or directory …`",
        builder().spawn("./myapp"),
    );
    row(
        &mut table,
        "``failed to spawn `git status`: …``",
        builder().spawn("git status"),
    );
    row(
        &mut table,
        "``failed to spawn `python3`: `python3` is a bare program name and env_clear() \
         removed PATH …``",
        builder().env_clear().spawn("python3"),
    );
    table.end();
    Ok(())
}

#[test]
#[cfg(unix)] // Windows does not say what has become of a helper.
fn rarer_messages_of_a_wait() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### Rarer messages of a wait");

    let mut t = sh("while :; do echo more; done")?;
    row(
        &mut table,
        "`… while waiting for 100ms of output silence`",
        t.wait_idle_for(Duration::from_millis(100), SOON),
    );
    drop(t);

    let cell = "``… while waiting for a row matching `^Total: [0-9]+$` ``";
    #[cfg(feature = "regex")]
    {
        let pattern = regex::Regex::new("^Total: [0-9]+$").expect("a pattern");
        row(
            &mut table,
            cell,
            up("")?.wait_until_matches_for(&pattern, SOON),
        );
    }
    #[cfg(not(feature = "regex"))]
    assert_eq!(table.next()[0], cell);

    let frame = |n| format!(r"\e[?2026h{n}\e[?2026l");
    let mut t = up(&(1..=3).map(frame).collect::<String>())?;
    row(
        &mut table,
        "`… while waiting for a complete frame matching the predicate (3 complete frames observed)`",
        t.wait_frame_for(|_| false, SOON),
    );
    t.wait_frame(|s| s.contains("3"))?;
    row(
        &mut table,
        "`… — the application has not completed a repaint since the frame this terminal last \
         returned …`",
        t.wait_frame_for(|_| true, SOON),
    );

    let mut t = up(r"\e[?2026h")?;
    row(
        &mut table,
        "`… — the application is inside an unfinished DEC 2026 synchronized update …`",
        t.snapshot_after_for(|_| true, SOON),
    );
    row(
        &mut table,
        "`… — the application began a DEC 2026 synchronized update and has not ended it …`",
        t.wait_frame_for(|_| true, SOON),
    );
    t.resize(60, 10)?;
    row(
        &mut table,
        "`… — the DEC 2026 synchronized update the application began before the resize to 60x10 \
         has not ended …`",
        t.wait_frame_for(|_| true, SOON),
    );

    // It hides the cursor in answer to the resize, and draws nothing.
    let mut t = emit(&["up", "--resized", "--raw", r"\e[?25l", "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    row(
        &mut table,
        "`… — output has been read since the resize, but none of it drew anything …`",
        t.resize_and_wait_for(60, 10, |_| true, Duration::from_secs(2)),
    );

    let mut t = up(r"\e]2;half a title")?;
    row(
        &mut table,
        "`… inside an unfinished escape sequence …`",
        t.snapshot_after_for(|_| true, SOON),
    );

    // It takes as many questions as the system keeps answers for, and more.
    row_of_source(
        &mut table,
        "`… — note: the application is not reading its input (1 terminal reply could not be \
         delivered)`",
        "terminal.rs",
        " — note: the application is not reading its input ({} could not be delivered)",
    );

    let helper = "`… — the program has ended: exit code 3, and something it started still has \
                  the terminal open`";
    if cfg!(target_os = "linux") {
        let mut t = sh("sh -c 'trap \"\" HUP; echo up; sleep 60 2>/dev/null' & read _; exit 3")?;
        t.wait_until(|s| s.contains("up"))?;
        t.send(termlens::Key::Enter)?;
        // The wait can come before the end. Then it does not know of it yet.
        let mut outcome = t.wait_until_for(|_| false, SOON);
        for _ in 0..100 {
            match &outcome {
                Err(error) if !error.to_string().contains("has ended") => {
                    outcome = t.wait_until_for(|_| false, SOON);
                }
                _ => break,
            }
        }
        row(&mut table, helper, outcome);
    } else {
        // On macOS the end of a program takes the terminal from its helpers.
        assert_eq!(table.next()[0], helper);
    }

    // On a fast machine all of it is there at once.
    let says = ", and not all of its output is on the screen yet";
    row_of_source(
        &mut table,
        &format!("`… — the program has ended: exit code 3{says}`"),
        "terminal.rs",
        &format!("\"{says}\""),
    );

    let running = "`… — the program closed its terminal and is still running`";
    if cfg!(target_os = "linux") {
        let mut t = sh("exec </dev/null >/dev/null 2>&1; exec sleep 60")?;
        row(&mut table, running, t.wait_until(|_| false));
    } else {
        // macOS keeps the terminal open for as long as the program runs.
        assert_eq!(table.next()[0], running);
    }

    // The whole test program would have to ignore SIGCHLD, as the one of
    // `sigchld_ignored.rs` does.
    row_of_source(
        &mut table,
        "``i/o error: `myapp` exited and something else in this process reaped it, so its exit \
         status is lost …``",
        "terminal.rs",
        "`{}` exited and {}, so its exit status is lost ({error})",
    );

    // Nothing makes a Windows console fall silent.
    for how in ["yet", "at all"] {
        let says = format!(" — note: the Windows console has sent nothing {how}");
        row_of_source(
            &mut table,
            &format!("`…{says} …`"),
            "terminal.rs",
            &format!("\"{says}, "),
        );
    }
    table.end();
    Ok(())
}

#[test]
#[cfg(unix)] // Windows has no signals.
fn rarer_messages_about_input() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### Rarer messages about input");

    // It takes 1000 bytes every 20 ms, so the 200,000 need four seconds.
    let slow = ["up", "--loop", "--skip", "1000", "--sleep", "20ms"];
    let steps = [&["--raw-mode"][..], &slow].concat();
    let mut t = common::spawn_emit(builder().timeout(Duration::from_secs(2)), &steps)?;
    t.wait_until_for(|s| s.contains("up"), Duration::from_secs(30))?;
    row(
        &mut table,
        "``failed to send literal text to `myapp`: the application is reading its input more \
         slowly than the deadline allows …``",
        t.send_str(&"x".repeat(200_000)),
    );

    // It ends once the write has begun, which is far more than it reads.
    let mut t = sh("stty raw; echo up; head -c 1 >/dev/null")?;
    t.wait_until(|s| s.contains("up"))?;
    row(
        &mut table,
        "`…; this write of 200000 bytes had not finished …`",
        t.send_str(&"x".repeat(200_000)),
    );

    row_of_source(
        &mut table,
        "`failed to send …: the bytes were not acknowledged within …`",
        "terminal.rs",
        "\"the bytes were not acknowledged within {waited:?}",
    );

    for (cell, modes, call) in [
        (
            "`input not receivable: the application enabled button-event mouse tracking …`",
            r"\e[?1002h",
            Terminal::mouse_move as fn(&mut Terminal, u16, u16) -> termlens::Result<()>,
        ),
        (
            "`input not receivable: the application enabled press-and-release mouse tracking …`",
            r"\e[?1000h",
            Terminal::mouse_move,
        ),
        (
            "`input not receivable: the application enabled X10 mouse tracking …`",
            r"\e[?9h",
            Terminal::mouse_move,
        ),
    ] {
        row(&mut table, cell, call(&mut up(modes)?, 1, 1));
    }
    let mut t = common::spawn_emit(builder().size(300, 5), &["--raw", r"up\e[?1000h", "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    row(
        &mut table,
        "`input not receivable: mouse at (250, 2) is unrepresentable in the legacy mouse \
         encoding …`",
        t.click(250, 2),
    );
    row(
        &mut table,
        "`input not receivable: the application has not enabled focus reporting …`",
        up("")?.focus_in(),
    );

    let mut t = emit(&["bye"])?;
    t.wait_exit()?;
    row(
        &mut table,
        "``input not receivable: cannot deliver Term to `myapp`: the program has ended: exit \
         code 0``",
        t.signal(termlens::Signal::Term),
    );
    row_of_source(
        &mut table,
        "``i/o error: cannot deliver Term to `myapp`: Operation not permitted …``",
        "terminal.rs",
        "\"cannot deliver {signal:?} to `{}`: {error}\"",
    );
    row(
        &mut table,
        "`input not receivable: nothing to record …`",
        up("")?.record().stop(),
    );
    let screen = Screen::parse("size: 9x2  cursor: 0,0\nthe end\n")?;
    let waits_on_a_screen = || -> termlens::Result<()> {
        termlens::assert_screen_snapshot!(&screen, after = |_| true);
        Ok(())
    };
    row(
        &mut table,
        "`input not receivable: assert_screen_snapshot!(screen, after = …) …`",
        waits_on_a_screen(),
    );
    table.end();
    Ok(())
}

/// What Windows says of a script, which the other systems start.
const A_SCRIPT: &str =
    "`failed to spawn …: cannot execute …: Windows cannot start this kind of file`";

#[test]
#[cfg(windows)]
fn windows_does_not_start_a_script() -> termlens::Result<()> {
    let script = std::env::temp_dir().join(format!("termlens-script-{}.py", std::process::id()));
    std::fs::write(&script, "#!/usr/bin/env python3\n")?;
    let error = builder().spawn(&script).expect_err("it is no program");
    std::fs::remove_file(&script)?;
    assert_reads(A_SCRIPT, &error.to_string());
    Ok(())
}

#[test]
#[cfg(unix)] // Windows has no `#!`, and no mark that says what may be run.
fn rarer_messages_about_the_start() -> termlens::Result<()> {
    let mut table = Table::under(PAGE, "### Rarer messages about the start");
    let dir = std::env::temp_dir().join(format!("termlens-rarer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir)?;
    let name = |file: &std::path::Path| file.to_str().expect("a UTF-8 path").to_owned();
    row(
        &mut table,
        "`failed to spawn …: cannot execute …: it is a directory`",
        builder().spawn(name(&dir)),
    );
    let script = dir.join("script");
    common::write_script(&script, "#!/no/such/shell\n");
    row(
        &mut table,
        "`failed to spawn …: cannot execute …: its #! interpreter \"/bin/zsh\" does not exist`",
        builder().spawn(name(&script)),
    );
    let empty = dir.join("empty");
    common::write_script(&empty, "");
    row(
        &mut table,
        "`failed to spawn …: cannot execute …: Exec format error …`",
        builder().spawn(name(&empty)),
    );
    let plain = dir.join("plain");
    std::fs::write(&plain, "no program")?;
    row(
        &mut table,
        "`failed to spawn …: … is not executable …`",
        builder().spawn(name(&plain)),
    );
    assert_eq!(table.next()[0], A_SCRIPT);
    row(
        &mut table,
        "`failed to spawn …: current_dir(…) is not an existing directory`",
        builder().current_dir(dir.join("no-folder")).spawn("sh"),
    );
    std::fs::remove_dir_all(&dir)?;
    row(
        &mut table,
        "`failed to spawn …: no program name given …`",
        builder().spawn(""),
    );
    // A test of `spawn.rs` has such a start, without the whole terminal.
    row_of_source(
        &mut table,
        "``failed to spawn …: there is no PATH to look for `myapp` in …``",
        "spawn.rs",
        "\"there is no PATH to look for `{name}` in",
    );
    row(
        &mut table,
        "`invalid terminal size: …`",
        builder().size(1, 24).spawn("sh"),
    );
    row_of_source(
        &mut table,
        "`PTY error: …`",
        "error.rs",
        "#[error(\"PTY error: {message}\")]",
    );
    table.end();
    Ok(())
}

#[test]
fn other_messages() {
    let mut table = Table::under(PAGE, "### Other messages");
    row(
        &mut table,
        "`could not parse a saved screen: line 2: …`",
        Screen::parse("size: 4x1  cursor: 0,0\ntoo wide\n"),
    );
    // No output is known that makes it fail.
    let says = "the terminal emulator failed and the screen stopped advancing: ";
    row_of_source(
        &mut table,
        &format!("`{says}…`"),
        "error.rs",
        &format!("\"{says}{{detail}}"),
    );
    table.end();
}

/// Set for a run of this binary in which [`a_failure_of_its_own`] fails.
const FAILURE: &str = "TERMLENS_FAILS_WITH";

/// Fails in one of the three ways of the page's last table, in the run that
/// the test below starts, and passes in every other.
#[test]
fn a_failure_of_its_own() -> termlens::Result<()> {
    let Ok(way) = std::env::var(FAILURE) else {
        return Ok(());
    };
    let screen = Screen::parse("size: 9x2  cursor: 0,0\nthe end\n").expect("a screen");
    match way.as_str() {
        "wait" => {
            let mut t = emit(&["the end", "--wait"])?;
            t.wait_until(|s| s.contains("the end"))
                .expect("it is drawn");
            t.wait_until_for(|_| false, SOON)?;
        }
        "snapshot" => {
            let mut settings = insta::Settings::clone_current();
            settings.set_snapshot_path(std::env::var("TERMLENS_ARTIFACT_DIR").unwrap());
            let _in_force = settings.bind_to_scope();
            termlens::assert_screen_snapshot!(&screen);
        }
        "assert" => assert!(screen.contains("The end"), "{screen}"),
        "plain" => assert!(screen.contains("The end")),
        _ => panic!("no such way: {way}"),
    }
    Ok(())
}

/// What a test that fails in this way prints, and the files it leaves.
fn failure(way: &str, update: Option<&str>) -> std::io::Result<(String, Vec<String>)> {
    // Two of the tests here can ask for the same way at the same time.
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let name = format!("termlens-fails-{}-{call}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir)?;
    let mut run = common::rerun_self(&["emit"])?;
    run.args(["--exact", "a_failure_of_its_own", "--nocapture"])
        .env(FAILURE, way)
        .env("TERMLENS_ARTIFACT_DIR", &dir)
        .env("CI", "true")
        .env_remove("INSTA_UPDATE")
        .env_remove("INSTA_FORCE_PASS");
    if let Some(update) = update {
        run.env("INSTA_UPDATE", update);
    }
    let out = run.output()?;
    assert!(!out.status.success(), "{way} is meant to fail");
    let files = std::fs::read_dir(&dir)?
        .map(|file| file.map(|file| file.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    std::fs::remove_dir_all(&dir)?;
    let printed = [out.stdout, out.stderr].map(|text| String::from_utf8_lossy(&text).into_owned());
    Ok((printed.concat(), files))
}

#[test]
fn a_screen_that_is_not_the_saved_one() -> std::io::Result<()> {
    let mut table = Table::under(PAGE, "### The screen is not the saved one");
    let named = table.next();
    assert_eq!(named[0], "`snapshot assertion for '…' failed …`");
    let (printed, _) = failure("snapshot", None)?;
    let says = printed
        .lines()
        .find(|line| line.contains("snapshot assertion for"));
    assert_reads(&named[0], says.unwrap_or(&printed));
    table.end();
    Ok(())
}

#[test]
fn which_failures_leave_a_file() -> std::io::Result<()> {
    let mut table = Table::under(PAGE, "## Which failures leave a file");
    let shows = |printed: &str| printed.contains("size: ") && printed.contains("the end");

    let named = table.next();
    assert_eq!(named[0], "a wait that fails, or a key that cannot be sent");
    assert_eq!(named[2], "yes, in `TERMLENS_ARTIFACT_DIR`");
    let (printed, files) = failure("wait", None)?;
    assert!(shows(&printed), "{printed}");
    assert_eq!(files.len(), 1, "{files:?}");

    let named = table.next();
    assert_eq!(named[0], "a screen that is not the saved one");
    assert!(named[2].ends_with("In CI only with `INSTA_UPDATE=new`"));
    let (printed, files) = failure("snapshot", None)?;
    assert!(shows(&printed), "{printed}");
    assert_eq!(files, [""; 0], "{printed}");
    let (printed, files) = failure("snapshot", Some("new"))?;
    assert!(shows(&printed), "{printed}");
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].ends_with(".snap.new"), "{files:?}");

    let named = table.next();
    assert_eq!(named[0], "a plain `assert!`");
    assert!(
        named[1].ends_with("`assert!(…, \"{screen}\")`"),
        "{named:?}"
    );
    for (way, shown) in [("plain", false), ("assert", true)] {
        let (printed, files) = failure(way, None)?;
        assert_eq!(shows(&printed), shown, "{way}: {printed}");
        assert_eq!(files, [""; 0], "{way}");
    }
    table.end();
    Ok(())
}
