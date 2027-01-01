//! Integration tests against the `emit` fixture: spawning, waiting,
//! environment control, exit codes, and the failure modes (timeout / EOF).
//!
//! These run headless — CI runners have no TTY, the harness makes its own.
//!
//! Pattern note: every program that must *print something we assert on*
//! ends with a `--wait`, and we send Enter only after the assertion.
//! Output written immediately before exit can be discarded by macOS's PTY
//! teardown ("The instant-exit caveat" in docs/DESIGN.md); keeping the child alive until the harness
//! has seen the bytes makes these tests deterministic on every platform.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use termlens::{Error, Key, Terminal};

mod common;

/// The `emit` fixture from the default builder; steps are documented in
/// `fixtures/emit/src/main.rs`.
fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::emit(steps)
}

#[test]
fn echo_reaches_the_screen_and_child_exits_cleanly() -> termlens::Result<()> {
    let mut t = emit(&["hello from a real PTY\n", "--wait"])?;
    t.wait_until(|s| s.contains("hello from a real PTY"))?;
    t.send(Key::Enter)?;
    let status = t.wait_exit()?;
    assert!(status.success(), "full status: {status}");
    assert_eq!(status.code(), Some(0));
    Ok(())
}

#[test]
fn exit_codes_are_reported() -> termlens::Result<()> {
    // The `--wait` keeps the exit from racing PTY setup; the line discipline
    // buffers our Enter even if it lands before the read starts.
    let mut t = emit(&["--wait", "--exit", "7"])?;
    t.send(Key::Enter)?;
    let status = t.wait_exit()?;
    assert!(!status.success());
    assert_eq!(status.code(), Some(7), "full status: {status}");

    // Idempotent: a second wait returns the cached status.
    assert_eq!(t.wait_exit()?, status);
    Ok(())
}

#[test]
#[cfg_attr(windows, ignore = "Windows has no signals")]
fn signal_deaths_are_reported_as_signals_not_exit_codes() -> termlens::Result<()> {
    let mut t = emit(&["--wait", "--kill-self"])?;
    t.send(Key::Enter)?;
    let status = t.wait_exit()?;
    assert!(!status.success());
    // strsignal spelling differs per libc ("Terminated" / "Terminated: 15"),
    // but the word is stable on both CI platforms.
    let signal = status.signal().unwrap_or_else(|| {
        panic!("expected a signal death, got: {status}");
    });
    assert!(signal.contains("Terminated"), "signal was: {signal}");
    Ok(())
}

#[test]
fn env_vars_reach_the_child() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().env("TERMTEST_MARKER", "42"),
        &["marker=", "--env", "TERMTEST_MARKER", "--wait"],
    )?;
    t.wait_until(|s| s.contains("marker=42"))?;
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

#[test]
fn envs_accepts_common_pair_iterators() {
    let vec_vars = vec![(String::from("VEC_KEY"), String::from("vec-value"))];
    let map_vars = HashMap::from([("MAP_KEY", "map-value")]);

    let _ = Terminal::builder()
        .envs([("ARRAY_KEY", "array-value")])
        .envs(vec_vars)
        .envs(map_vars)
        .envs(std::env::vars().take(0));
}

#[test]
fn envs_and_env_preserve_order_and_duplicates() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .env("VALUE", "env-first")
            .envs([("VALUE", "envs-first"), ("SECOND", "two")])
            .env("VALUE", "env-last")
            .envs([("THIRD", "three"), ("VALUE", "envs-last")]),
        &[
            "value=", "--env", "VALUE", " second=", "--env", "SECOND", " third=", "--env", "THIRD",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("value=envs-last second=two third=three"))?;
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

#[test]
fn env_clear_hands_the_child_exactly_the_builder_environment() -> termlens::Result<()> {
    // Enumerate the whole environment rather than probing one name, so a
    // leaked variable cannot arrive unnoticed: SHELL did, filled in by the
    // PTY layer from the host's login shell (#221). The fixture prints its
    // own environment — no shell, which would add PWD and friends of its own
    // — and is spawned by absolute path, because PATH is gone.
    let mut t = common::spawn_emit(
        Terminal::builder().env_clear().env("MARKER", "1"),
        &["--environ"],
    )?;
    assert!(t.wait_exit()?.success());
    let screen = t.screen();
    let mut vars: Vec<String> = screen
        .text()
        .lines()
        .filter(|line| line.contains('='))
        // Windows on ARM puts this one into every process itself.
        .filter(|line| !(cfg!(windows) && line.starts_with("PROCESSOR_ARCHITECTURE=")))
        .map(str::to_owned)
        .collect();
    vars.sort();
    assert_eq!(
        vars,
        ["MARKER=1", "SHELL=/bin/sh", "TERM=xterm-256color"],
        "the child's environment is not a function of the builder alone:\n{screen}"
    );
    Ok(())
}

#[test]
fn env_clear_blocks_inheritance_but_keeps_explicit_vars_and_term() -> termlens::Result<()> {
    // Probe a variable the parent always has and no program synthesizes:
    // HOME on Unix, USERPROFILE on Windows, which has no HOME unless a shell
    // put one there. Not PATH: shells synthesize a compiled-in default when
    // none is inherited, so PATH can't distinguish "inherited" from
    // "defaulted".
    let inherited = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    assert!(
        std::env::var_os(inherited).is_some(),
        "test needs {inherited} in the parent env"
    );
    let mut t = common::spawn_emit(
        Terminal::builder()
            .envs([("KEPT_BEFORE", "yes")])
            .env_clear()
            .envs([("KEPT_AFTER", "also")]),
        &[
            "inherited=",
            "--env",
            inherited,
            " term=",
            "--env",
            "TERM",
            " before=",
            "--env",
            "KEPT_BEFORE",
            " after=",
            "--env",
            "KEPT_AFTER",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("before=yes after=also"))?;
    let screen = t.screen();
    assert!(
        screen.contains("inherited=unset"),
        "{inherited} leaked through env_clear:\n{screen}"
    );
    assert!(
        screen.contains("term=xterm-256color"),
        "default TERM missing:\n{screen}"
    );
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

/// `COLUMNS` and `LINES` are not inherited (#709). curses and `tput` take
/// them over the terminal's own size, so a test run from a shell that
/// exports them had its program lay out at that shell's width, not at the
/// PTY's, and keep doing so after a resize. Set on the builder they still
/// reach the child, as any variable does.
///
/// The test process cannot set its own environment safely while other
/// tests run, so it runs itself again with both set, and that run is the
/// one that spawns. A third variable set the same way shows the run did
/// inherit the rest.
#[test]
fn columns_and_lines_are_not_inherited_but_can_be_set() -> termlens::Result<()> {
    const NAME: &str = "columns_and_lines_are_not_inherited_but_can_be_set";
    const CHILD: &str = "TERMLENS_COLUMNS_LINES_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = common::rerun_self(&["emit"])?
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("COLUMNS", "200")
            .env("LINES", "50")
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
    let steps = [
        "kept=",
        "--env",
        CHILD,
        " columns=",
        "--env",
        "COLUMNS",
        " lines=",
        "--env",
        "LINES",
        " .",
        "--wait",
    ];
    let mut t = common::spawn_emit(Terminal::builder().size(40, 10), &steps)?;
    t.wait_until(|s| s.contains(" ."))?;
    assert!(
        t.screen().contains("kept=1 columns=unset lines=unset ."),
        "{}",
        t.screen()
    );
    t.send(Key::Enter)?;
    t.wait_exit()?;

    let mut t = common::spawn_emit(
        Terminal::builder().size(40, 10).env("COLUMNS", "33"),
        &steps,
    )?;
    t.wait_until(|s| s.contains(" ."))?;
    assert!(
        t.screen().contains("kept=1 columns=33 lines=unset ."),
        "{}",
        t.screen()
    );
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

/// The program has the variables of the test process, and is looked for with
/// them. On Windows it had the values of the registry wherever there is one:
/// `PATH`, and the folder for temporary files. So what a step of a workflow put
/// on `PATH` was not found, and a name alone was found in the current folder.
///
/// The run that spawns has a `PATH` and a `TMP` of its own, and stands in the
/// folder of the program.
#[test]
fn the_variables_and_the_path_are_those_of_the_test_process() -> termlens::Result<()> {
    const NAME: &str = "the_variables_and_the_path_are_those_of_the_test_process";
    const CHILD: &str = "TERMLENS_VARIABLES_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let emit = common::fixture_bin("emit");
        let folder = emit.parent().expect("a file is in a folder");
        let out = common::rerun_self(&["emit"])?
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("PATH", folder)
            .env("TMP", "its own")
            .current_dir(folder)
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
    let builder = || {
        Terminal::builder()
            .size(40, 10)
            .timeout(Duration::from_secs(30))
            .args(["tmp=", "--env", "TMP", " .", "--wait"])
    };
    let drawn = |t: termlens::Result<Terminal>| {
        let mut t = t?;
        t.wait_until(|s| s.contains("tmp=its own ."))?;
        t.send(Key::Enter)?;
        t.wait_exit()
    };
    drawn(builder().spawn("emit"))?;

    // On `PATH` alone, and the file is right here. A path finds it.
    let file = format!("emit{}", std::env::consts::EXE_SUFFIX);
    let here = builder().env("PATH", "nowhere").spawn(&file);
    let here = here.unwrap_err().to_string();
    assert!(here.contains("there is no program `emit"), "{here}");
    drawn(builder().env("PATH", "nowhere").spawn("./emit"))?;
    Ok(())
}

#[test]
fn explicit_term_overrides_the_default() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().env("TERM", "vt100"),
        &["term=", "--env", "TERM", "--wait"],
    )?;
    t.wait_until(|s| s.contains("term=vt100"))?;
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

#[test]
fn send_str_and_enter_round_trip_through_the_line_discipline() -> termlens::Result<()> {
    // The line discipline echoes what is typed onto row 0 and moves to row
    // 1; the fixture then writes the line it read, with a suffix the echo
    // cannot have produced — so the wait proves the round trip, not the echo.
    let mut t = emit(&["--echo-line", " back", "--wait"])?;
    t.send_str("hello")?;
    // Windows' own console can keep the last of several inputs in a row back
    // until more is typed (#978), so Enter waits for the echo.
    t.wait_until(|s| s.contains("hello"))?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("hello back"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn timeout_error_embeds_the_screen_dump() {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["something visible\n", "--echo"],
    )
    .unwrap();
    // The embedded screen is what is asserted on, so the text has to be
    // there before the wait that must expire — and only that wait gets the
    // short deadline.
    t.wait_until(|s| s.contains("something visible")).unwrap();
    // `--echo` keeps the terminal open forever; the predicate can never hold.
    let err = t
        .wait_until_for(|s| s.contains("never printed"), Duration::from_millis(400))
        .unwrap_err();

    let Error::Timeout { ref screen, .. } = err else {
        panic!("expected Error::Timeout, got: {err}");
    };
    assert!(screen.contains("something visible"));

    let msg = err.to_string();
    assert!(msg.contains("timed out after 400ms"), "{msg}");
    assert!(msg.contains("--- screen at timeout ---"), "{msg}");
    assert!(msg.contains("something visible"), "{msg}");
    // Drop now kills the still-running child — no zombies.
}

#[test]
fn waits_fail_fast_on_eof_instead_of_burning_the_timeout() {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["bye\n", "--wait"],
    )
    .unwrap();
    // Deterministic sequencing: observe the output, then let the child
    // exit, then wait for something that can never appear.
    t.wait_until(|s| s.contains("bye")).unwrap();
    t.send(Key::Enter).unwrap();

    let start = Instant::now();
    let err = t.wait_until(|s| s.contains("never printed")).unwrap_err();
    let elapsed = start.elapsed();

    assert!(matches!(err, Error::Eof { .. }), "expected Eof, got: {err}");
    assert!(err.to_string().contains("--- final screen ---"));
    assert!(err.screen().unwrap().contains("bye"));
    assert!(
        elapsed < Duration::from_secs(10),
        "EOF should fail fast, took {elapsed:?}"
    );
}

/// `wait_until` hands back the screen that its predicate accepted, and not
/// the one of a moment later (#982): this program never stops repainting.
#[test]
fn wait_until_returns_the_screen_its_predicate_accepted() -> termlens::Result<()> {
    // Windows' own console draws some of the pictures only, and can meet the
    // same one of two each time for seconds.
    let shown = if cfg!(all(windows, not(newer_conpty))) {
        "40ms"
    } else {
        "1ms"
    };
    let steps = [
        "--loop", "--raw", r"\rthis", "--sleep", shown, "--raw", r"\rthat", "--sleep", shown,
    ];
    let mut t = emit(&steps)?;
    for _ in 0..25 {
        // The reader waits while a predicate runs and has more to apply once
        // it returns: looked at again, a third of these screens had changed.
        let accepts = |word: &'static str| {
            move |s: &termlens::Screen| {
                let accepted = s.contains(word);
                if accepted {
                    std::thread::sleep(Duration::from_millis(1));
                }
                accepted
            }
        };
        let screen = t.wait_until(accepts("this"))?;
        assert!(screen.contains("this"), "{screen}");
        let screen = t.wait_until_for(accepts("that"), Duration::from_secs(5))?;
        assert!(screen.contains("that"), "{screen}");
    }
    Ok(())
}

#[test]
fn wait_idle_resolves_in_output_gaps() -> termlens::Result<()> {
    let mut t = emit(&["a", "--sleep", "1.5s", "b", "--wait"])?;
    t.wait_until(|s| s.contains("a"))?;
    let screen = t.wait_idle(Duration::from_millis(200))?;
    assert!(screen.contains("a"));
    assert!(
        !screen.contains("b"),
        "wait_idle resolved too late:\n{screen}"
    );

    t.wait_until(|s| s.contains("b"))?;
    t.send(Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

#[test]
fn spawn_failure_surfaces_instead_of_hanging() {
    // Depending on the platform, exec failure is reported at spawn time or
    // as a fast, non-zero child exit. Both are fine; hanging is not.
    match Terminal::builder().spawn("/definitely/not/a/real/binary") {
        Err(_) => {}
        Ok(mut t) => {
            let status = t.wait_exit().expect("child should exit, not hang");
            assert!(!status.success());
        }
    }
}
