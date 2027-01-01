//! What the waits for a screen at rest count from (#988): the last output or
//! the last input, whichever came later, and not before the program has drawn
//! something. `wait_idle`, `wait_stable`, `snapshot_after` and the macro built
//! on them took a screen from before an input for the answer to it, and the
//! blank one of a program that had yet to start for its first.

use std::time::{Duration, Instant};

use termlens::{Error, Key, Screen, Terminal};

mod common;

fn builder() -> termlens::TerminalBuilder {
    Terminal::builder()
        .size(40, 6)
        .env_clear()
        .timeout(Duration::from_secs(30))
}

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(builder(), steps)
}

/// Every wait for a screen at rest, with a quiet time of its own where it
/// takes one. `snapshot_after` asks for 100 ms, and its predicate is no help
/// here: it holds on any screen, the old one and the blank one too.
type Settle = fn(&mut Terminal, Duration) -> termlens::Result<Screen>;
const SETTLES: [(&str, Settle); 3] = [
    ("wait_idle", |t, quiet| t.wait_idle(quiet)),
    ("wait_stable", |t, quiet| t.wait_stable(quiet)),
    ("snapshot_after", |t, _| t.snapshot_after(|_| true)),
];

/// The same with a deadline, for a wait that must not end by itself.
type SettleFor = fn(&mut Terminal, Duration, Duration) -> termlens::Result<Screen>;
const SETTLES_FOR: [(&str, SettleFor); 3] = [
    ("wait_idle_for", |t, quiet, by| t.wait_idle_for(quiet, by)),
    ("wait_stable_for", |t, quiet, by| {
        t.wait_stable_for(quiet, by)
    }),
    ("snapshot_after_for", |t, _, by| {
        t.snapshot_after_for(|_| true, by)
    }),
];

const NOTHING_DRAWN: &str = "the program has drawn nothing since it was started";

/// Runs the cases side by side, as each spends its time waiting, and fails
/// with the first that did.
///
/// On Windows a few at a time. There each has a `conhost.exe` besides its
/// program, and with sixty of them, next to the other tests, a runner had no
/// more room: `CreateProcessW` failed with "Not enough memory resources are
/// available to process this command".
fn all_at_once(cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>>) {
    const AT_ONCE: usize = if cfg!(windows) { 8 } else { 64 };
    let mut cases = cases.into_iter().peekable();
    while cases.peek().is_some() {
        let some = cases.by_ref().take(AT_ONCE);
        let running: Vec<_> = some.map(std::thread::spawn).collect();
        for case in running {
            match case.join() {
                Ok(result) => result.expect("a case failed"),
                Err(panicked) => std::panic::resume_unwind(panicked),
            }
        }
    }
}

/// The terminal's own echo of a key is the answer here: it comes at once and
/// without the program, however busy the machine is. A wait that took the
/// quiet before the key for its own returned the screen without it.
#[test]
fn the_screen_from_before_a_key_is_not_the_answer_to_it() -> termlens::Result<()> {
    for (name, settle) in SETTLES {
        let mut t = emit(&["menu ", "--wait"])?;
        t.wait_until(|s| s.contains("menu"))?;
        let before = settle(&mut t, Duration::from_millis(100))?;
        assert!(!before.contains("menu x"), "{name}: {before}");
        t.send(Key::Char('x'))?;
        let after = settle(&mut t, Duration::from_millis(100))?;
        assert!(after.contains("menu x"), "{name}: {after}");
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success(), "{name}");
    }
    Ok(())
}

/// Every kind of input there is, to a program that answers 50 ms after the
/// first byte of it. The quiet time is long enough for a machine that is slow
/// to wake the program up. As much quiet lies before the input, so a wait to
/// which the input is none is over at once.
#[cfg(unix)]
#[test]
fn every_kind_of_input_is_waited_for() {
    use termlens::{MouseButton, Scroll, Signal};

    type Input = fn(&mut Terminal) -> termlens::Result<()>;
    const INPUTS: [(&str, Input); 14] = [
        ("send", |t| t.send(Key::Down)),
        ("send_after", |t| {
            t.send_after(Duration::from_millis(1), Key::Down)
        }),
        ("send_str", |t| t.send_str("x")),
        ("paste", |t| t.paste("x")),
        ("focus_in", |t| t.focus_in()),
        ("focus_out", |t| t.focus_out()),
        ("click", |t| t.click(1, 1)),
        ("click_with", |t| t.click_with(MouseButton::Right, 1, 1)),
        ("drag", |t| t.drag(MouseButton::Left, 1, 1, 2, 1)),
        ("mouse_move", |t| t.mouse_move(1, 1)),
        ("mouse_down", |t| t.mouse_down(MouseButton::Left, 1, 1)),
        ("mouse_up", |t| t.mouse_up(MouseButton::Left, 1, 1)),
        ("scroll", |t| t.scroll(1, 1, Scroll::Down)),
        ("signal", |t| t.signal(Signal::Usr1)),
    ];
    // Reports of the mouse, of motion without a button and of the focus, in
    // SGR form; pastes in brackets. `dd` reads one byte without waiting for a
    // line, and the rest stays unread.
    const APP: &str = r#"stty -icanon -echo
        trap 'sleep 0.05; printf " answer"' USR1
        printf '\033[?1003h\033[?1006h\033[?1004h\033[?2004hmenu'
        if [ "$1" = signal ]; then while :; do sleep 0.01; done; fi
        dd bs=1 count=1 >/dev/null 2>&1
        sleep 0.05; printf ' answer'; sleep 60"#;
    const QUIET: Duration = Duration::from_secs(1);

    let mut cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>> = Vec::new();
    for (input, send) in INPUTS {
        for (name, settle) in &SETTLES[..2] {
            cases.push(Box::new(move || {
                let what = format!("{name} after {input}");
                let mut t = builder()
                    .args(["-c", APP, "app", input])
                    .env("PATH", "/usr/bin:/bin")
                    .spawn("/bin/sh")?;
                t.wait_until(|s| s.contains("menu"))?;
                let before = settle(&mut t, QUIET)?;
                assert!(!before.contains("answer"), "{what}: {before}");
                send(&mut t)?;
                let after = settle(&mut t, QUIET)?;
                assert!(after.contains("menu answer"), "{what}: {after}");
                Ok(())
            }));
        }
    }
    all_at_once(cases);
}

/// A key that the program does not react to: the wait is over once the
/// terminal has been quiet for as long as was asked, neither at once nor at
/// the deadline. A busy machine can only make it longer.
#[test]
fn an_input_that_changes_nothing_is_waited_out() -> termlens::Result<()> {
    for (name, settle) in SETTLES {
        // `snapshot_after` and the macro ask for 100 ms.
        let quiet = Duration::from_millis(if name == "snapshot_after" { 100 } else { 300 });
        let mut t = emit(&["menu", "--raw-mode", "--wait"])?;
        t.wait_until(|s| s.contains("menu"))?;
        settle(&mut t, quiet)?;
        let sent = Instant::now();
        t.send(Key::Char('x'))?;
        let screen = settle(&mut t, quiet)?;
        assert!(
            sent.elapsed() >= quiet,
            "{name}: over after {:?}, with {quiet:?} to be quiet for",
            sent.elapsed()
        );
        assert!(screen.contains("menu"), "{name}: {screen}");
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success(), "{name}");
    }
    Ok(())
}

/// An answer may take longer than the quiet time, as long as it goes on: each
/// piece of it starts the quiet time again. Here a second of quiet is asked
/// for, and the answer takes half as long again at least.
#[test]
fn an_answer_in_pieces_is_waited_for_to_its_end() {
    let mut steps = vec!["menu", "--wait"];
    for _ in 0..30 {
        steps.extend(["--sleep", "50ms", "."]);
    }
    steps.extend(["the end", "--wait"]);
    let mut cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>> = Vec::new();
    for (name, settle) in &SETTLES[..2] {
        let steps = steps.clone();
        cases.push(Box::new(move || {
            let mut t = emit(&steps)?;
            t.wait_until(|s| s.contains("menu"))?;
            t.send(Key::Enter)?;
            let screen = settle(&mut t, Duration::from_secs(1))?;
            assert!(screen.contains("the end"), "{name}: {screen}");
            Ok(())
        }));
    }
    all_at_once(cases);
}

/// A program is not finished before it has begun: whatever it writes first
/// that shows nothing, and however long after the start its first text comes,
/// that text is on the screen the wait returns. Until 0.12 the two last rows
/// of delays gave a blank one, every time.
#[test]
fn a_program_is_waited_for_until_it_has_drawn_something() {
    const SHOW_NOTHING: [&str; 4] = [
        "",
        r"\e[?1049h\e[2J\e[H",
        r"\e]0;title\a\e[?25l\e[?2004h\a\e[3;3H\e[H",
        r"\e[?25l  \r\n  \e[3;3H",
    ];
    let mut cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>> = Vec::new();
    for first in SHOW_NOTHING {
        for delay in ["0ms", "50ms", "90ms", "150ms", "300ms"] {
            for (name, settle) in SETTLES {
                cases.push(Box::new(move || {
                    let mut t = emit(&["--raw", first, "--sleep", delay, "here I am", "--wait"])?;
                    let screen = settle(&mut t, Duration::from_millis(100))?;
                    assert!(
                        screen.contains("here I am"),
                        "{name}, {first:?} and {delay}: {screen}"
                    );
                    Ok(())
                }));
            }
        }
    }
    all_at_once(cases);
}

/// A program that draws nothing and keeps running is never done, and the
/// message says why. What it had set besides makes no difference, and nor
/// does what nobody can see: blanks, and where a hidden cursor is. For a
/// clear that comes once the console has begun to paint, the one that is part
/// of Windows paints every row, and leaves the hidden cursor on the last.
#[test]
fn a_program_that_draws_nothing_is_named_as_the_reason() {
    let shows_nothing: &[&str] = &[
        "",
        r"\e]0;title\a\e[?25l\e[?1049h\e[2J",
        r"\e[?25l  \r\n  \e[3;3H",
        // Uploaded and not placed, then placed before the upload ended.
        // Windows' own console passes neither on (#149).
        r"\e_Ga=t,i=1,f=24,s=1,v=1;AAAA\e\\",
        r"\e_Ga=t,i=1,f=24,s=2,v=1,m=1;AAAA\e\\\e_Ga=p,i=1,C=1\e\\",
    ];
    let own_console = cfg!(all(windows, not(newer_conpty)));
    let shows_nothing = &shows_nothing[..if own_console { 3 } else { 5 }];
    let mut cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>> = Vec::new();
    for first in shows_nothing {
        for delay in ["0ms", "300ms"] {
            for (name, settle) in SETTLES_FOR {
                cases.push(Box::new(move || {
                    let first = format!(r"{first}\a");
                    let what = format!("{name}, {first:?} after {delay}");
                    let mut t = emit(&["--sleep", delay, "--raw", &first, "--wait"])?;
                    let quiet = Duration::from_millis(50);
                    match settle(&mut t, quiet, Duration::from_secs(1)) {
                        Err(error @ Error::Timeout { .. }) => {
                            assert!(error.to_string().contains(NOTHING_DRAWN), "{what}: {error}");
                        }
                        other => {
                            let cursor = t.screen().cursor();
                            panic!("{what}: nothing was drawn: {other:?}, cursor {cursor:?}");
                        }
                    }
                    t.wait_until(|s| s.bells() > 0)?;
                    // The next thing it draws ends the wait: here the newline
                    // that the terminal echoes, and the end of the program.
                    t.send(Key::Enter)?;
                    settle(&mut t, quiet, Duration::from_secs(30))?;
                    Ok(())
                }));
            }
        }
    }
    all_at_once(cases);
}

/// The reason is given only where it is one.
#[test]
fn a_program_that_has_drawn_is_not_said_to_have_drawn_nothing() -> termlens::Result<()> {
    // Written and then cleared, with output that goes on.
    let mut t = emit(&["--raw", r"text\e[2J\e[H", "--loop", "--raw", r"\a"])?;
    t.wait_until(|s| s.bells() > 0)?;
    match t.wait_idle_for(Duration::from_secs(2), Duration::from_millis(300)) {
        Err(error @ Error::Timeout { .. }) => {
            assert!(!error.to_string().contains(NOTHING_DRAWN), "{error}");
        }
        other => panic!("the output goes on: {other:?}"),
    }
    Ok(())
}

/// What counts as drawn is whatever can be seen: a coloured cell, a cursor
/// that is not where it began, also after a line feed or blanks. Also when
/// the wait has looked before that, and found nothing.
#[test]
fn whatever_can_be_seen_counts_as_drawn() {
    let mut cases: Vec<Box<dyn FnOnce() -> termlens::Result<()> + Send>> = Vec::new();
    for drawn in [r"\e[41m\e[K\e[m", r"\e[3;5H", r"\n", "   "] {
        for delay in ["0ms", "300ms"] {
            for (name, settle) in SETTLES {
                cases.push(Box::new(move || {
                    let mut t = emit(&["--sleep", delay, "--raw", drawn, "--wait"])?;
                    let screen = settle(&mut t, Duration::from_millis(50))?;
                    let first = screen.cell(0, 0).expect("a cell");
                    let touched = screen.cursor() != (0, 0, true)
                        || first.style().bg != termlens::Color::Default;
                    assert!(touched, "{name}, {drawn:?} after {delay}: {screen}");
                    Ok(())
                }));
            }
        }
    }
    all_at_once(cases);
}

/// A program that shows nothing but an image, and leaves the cursor where it
/// was. Neither changes a cell.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn an_image_counts_as_drawn() -> termlens::Result<()> {
    const IMAGES: [&str; 3] = [
        r"\e_Ga=T,f=24,s=1,v=1,C=1;AAAA\e\\",
        r"\e_Ga=t,i=1,f=24,s=1,v=1;AAAA\e\\\e_Ga=p,i=1,C=1\e\\",
        r"\e[?80h\ePq#0;2;0;0;0#0~\e\\\e[H",
    ];
    for image in IMAGES {
        for (name, settle) in SETTLES {
            let mut t = emit(&["--raw", image, "--wait"])?;
            let screen = settle(&mut t, Duration::from_millis(50))?;
            assert_eq!(screen.graphics().total(), 1, "{name}, {image:?}");
            assert_eq!(screen.cursor(), (0, 0, true), "{name}, {image:?}");
        }
    }
    Ok(())
}

/// Nothing more comes from a program that has ended, so its blank screen is
/// the last one.
#[test]
fn a_program_that_ends_without_drawing_is_not_waited_for() -> termlens::Result<()> {
    for (name, settle) in SETTLES {
        let mut t = emit(&[])?;
        let screen = settle(&mut t, Duration::from_millis(50))?;
        assert!(screen.text().trim().is_empty(), "{name}: {screen}");
        assert!(t.wait_exit()?.success(), "{name}");
    }
    Ok(())
}

/// The same while something it started keeps the terminal open, so that no
/// end of the output says so. (The hang-up at the end of the program would end
/// a helper that does not ignore it.) The status is still there for
/// `wait_exit`, and a wait after that one returns as well.
#[cfg(unix)]
#[test]
fn a_helper_left_behind_does_not_hold_up_the_wait() -> termlens::Result<()> {
    for (name, settle) in SETTLES_FOR {
        let mut t = builder()
            .args(["-c", "trap '' HUP; sleep 60 & exit 3"])
            .env("PATH", "/usr/bin:/bin")
            .spawn("/bin/sh")?;
        let (quiet, by) = (Duration::from_millis(50), Duration::from_secs(10));
        let screen = settle(&mut t, quiet, by)?;
        assert!(screen.text().trim().is_empty(), "{name}: {screen}");
        assert_eq!(t.wait_exit()?.code(), Some(3), "{name}");
        settle(&mut t, quiet, by)?;
    }
    Ok(())
}
