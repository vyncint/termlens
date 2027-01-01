//! A picture that the application finished before a resize is no answer to it,
//! also when termlens has not read it by then (#989).
//!
//! Unix only: ConPTY repaints the old screen after a resize by itself, so
//! there is nothing to tell apart there.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use termlens::{Error, Key, Screen, Terminal};

mod common;

/// Copies the frames from a file to the terminal, says so by making another
/// file, and draws one frame for each resize. What `cat` has written is in
/// the PTY then, or with termlens.
const APP: &str = r#"trap 'printf "\033[?2026h\033[2J\033[Hnew\033[?2026l"' WINCH
stty -echo
cat "$1"
: >"$2"
while :; do sleep 0.01; done"#;

/// A screen, the frames that are drawn before the resize, and the lines of
/// each: the rows of the issue, from a few hundred bytes to what a PTY holds.
const CASES: [((u16, u16), usize, usize); 5] = [
    ((80, 24), 3, 4),
    ((80, 24), 3, 10),
    ((80, 24), 20, 4),
    ((200, 60), 3, 30),
    ((300, 100), 2, 20),
];

fn frames((cols, _): (u16, u16), count: usize, lines: usize) -> String {
    let line = "x".repeat(usize::from(cols) - 10);
    let mut all = String::new();
    for frame in 1..=count {
        all.push_str("\x1b[?2026h\x1b[H");
        for _ in 0..lines {
            all.push_str(&format!("old {frame} {line}\r\n"));
        }
        all.push_str("\x1b[?2026l");
    }
    all
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait_for(file: &Path) {
    let by = Instant::now() + Duration::from_secs(30);
    while !file.exists() {
        assert!(Instant::now() < by, "{} did not appear", file.display());
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The application has written everything when the resize comes, and answers
/// it with one frame, `new`. Until 0.12 the first frame after the resize was
/// an old one in most runs, which has the new size and the old layout, and so
/// was the screen of `resize_and_wait`.
#[test]
fn a_frame_from_before_a_resize_does_not_answer_it() -> termlens::Result<()> {
    type Answer = fn(&mut Terminal, u16, u16) -> termlens::Result<Screen>;
    const ANSWERS: [(&str, Answer); 2] = [
        ("resize and wait_frame", |t, cols, rows| {
            t.resize(cols, rows)?;
            t.wait_frame(|_| true)
        }),
        ("resize_and_wait", |t, cols, rows| {
            t.resize_and_wait(cols, rows, |s| !s.text().trim().is_empty())
        }),
    ];
    const RUNS: usize = 5;

    let dir = Dir(PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("resize-old-output-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0)?;
    let mut old = Vec::new();
    for ((cols, rows), count, lines) in CASES {
        let drawn = dir.0.join("frames");
        std::fs::write(&drawn, frames((cols, rows), count, lines))?;
        for (name, answer) in ANSWERS {
            let mut wrong = 0;
            for run in 0..RUNS {
                let written = dir
                    .0
                    .join(format!("written-{cols}-{count}-{lines}-{name}-{run}"));
                let mut t = Terminal::builder()
                    .size(cols, rows)
                    .timeout(Duration::from_secs(30))
                    .args(["-c", APP, "app"])
                    .arg(&drawn)
                    .arg(&written)
                    .spawn("/bin/sh")?;
                wait_for(&written);
                let screen = answer(&mut t, cols + 20, rows + 6)?;
                assert_eq!(screen.size(), (cols + 20, rows + 6));
                wrong += usize::from(!screen.contains("new"));
            }
            if wrong > 0 {
                old.push(format!(
                    "{cols}x{rows}, {count} frames of {lines} lines, {name}: {wrong} of {RUNS}"
                ));
            }
        }
    }
    assert!(old.is_empty(), "an old picture was the answer: {old:#?}");
    Ok(())
}

/// Less than the second that a resize waits at most, and far more than it
/// takes where it does not come to that: 50 ms here at the most.
const NOT_THE_LIMIT: Duration = Duration::from_millis(900);

/// The fastest of some resizes, as a busy machine can make any one of them
/// slow. One that is not held up ends it.
fn fastest(t: &mut Terminal) -> termlens::Result<Duration> {
    let (cols, rows) = t.screen().size();
    let mut fastest = Duration::MAX;
    for n in 1..=5 {
        let at = Instant::now();
        t.resize(cols - 1 - n % 2, rows)?;
        fastest = fastest.min(at.elapsed());
        if fastest < NOT_THE_LIMIT {
            break;
        }
    }
    Ok(fastest)
}

/// What a resize waits for is the output from before it. So it goes ahead
/// beside an application that writes on and on, and whose output never ends
/// for the reader.
#[test]
fn an_application_that_never_stops_writing_does_not_hold_a_resize_up() -> termlens::Result<()> {
    let text = format!(r"{}\r\n", "x".repeat(1000));
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw-mode", "ready", "--wait", "--loop", "--raw", &text],
    )?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.scrollback_rows() > 0)?;
    let took = fastest(&mut t)?;
    assert!(took < NOT_THE_LIMIT, "{took:?}");
    Ok(())
}

/// A timeout shorter than that second is the limit of a resize as well. Here
/// each frame takes longer to apply than to write, so the reader does not
/// catch up in time.
#[test]
fn a_resize_keeps_to_a_short_timeout() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(300, 100)
            .timeout(Duration::from_millis(50)),
        &[
            "--raw-mode",
            "ready",
            "--wait",
            "--loop",
            "--raw",
            r"\e[?2026h\e[10;5Htick\e[H\e[?2026l",
            "--raw",
            r"\e[?2026h\e[10;5Htock\e[H\e[?2026l",
        ],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(30))?;
    t.send(Key::Enter)?;
    t.wait_frame_for(|_| true, Duration::from_secs(30))?;
    // The output backs up in this time.
    std::thread::sleep(Duration::from_millis(200));
    let took = fastest(&mut t)?;
    assert!(took < NOT_THE_LIMIT, "{took:?}");
    Ok(())
}

/// Nothing more comes from a program that has ended, so a resize is refused
/// without waiting for it.
#[test]
fn a_resize_after_the_end_is_refused_at_once() -> termlens::Result<()> {
    let mut t = common::spawn_emit(Terminal::builder().timeout(Duration::from_secs(30)), &["x"])?;
    assert!(t.wait_exit()?.success());
    let at = Instant::now();
    match t.resize(100, 30) {
        Err(Error::Write { screen, .. }) => assert_eq!(screen.size(), (80, 24)),
        other => panic!("{other:?}"),
    }
    assert!(at.elapsed() < NOT_THE_LIMIT, "{:?}", at.elapsed());
    Ok(())
}
