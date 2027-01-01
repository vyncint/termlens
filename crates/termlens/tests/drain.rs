//! The drain must never block on a write it makes itself.
//!
//! The reader thread answers terminal queries. If it blocks writing a
//! reply into a full PTY input queue, it stops draining the master, the
//! child then blocks writing into a full output buffer, and neither side
//! can proceed — a permanent hang with no test input involved. This is
//! the one failure the harness must never produce, since a hung harness
//! cannot report anything at all.
//!
//! Every program here runs in `--raw-mode`, so replies are neither echoed
//! onto the grid nor held for a newline.

use std::time::{Duration, Instant};

use termlens::{Error, Key, Terminal};

mod common;

/// ~1000 cursor-position queries generate ~6 KB of replies from a child
/// that never reads its input: past macOS's tty input queue, though within
/// the 11 KB or more Linux takes in raw mode (see "Input" in `docs/LIMITATIONS.md`).
fn flood() -> termlens::Result<Terminal> {
    let queries = r"\e[6n".repeat(1000);
    common::spawn_emit(
        Terminal::builder()
            .size(80, 24)
            .env_clear()
            // answer_queries defaults to true: this is the default config.
            .timeout(Duration::from_secs(10)),
        &["--raw-mode", "--raw", &queries, "DONE\n", "--sleep", "3s"],
    )
}

#[test]
fn a_child_that_never_reads_its_replies_cannot_wedge_the_drain() {
    let mut t = flood().expect("spawn");
    // Not before the spawn: the first one in this process builds the
    // fixture, and its cargo waits while another one holds the lock.
    let start = Instant::now();

    // The child's own output must keep arriving: the drain is alive.
    t.wait_until(|s| s.contains("DONE"))
        .expect("the drain kept running, so DONE arrived");

    drop(t);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "teardown took {:?} — the drain or the reap is blocking",
        start.elapsed()
    );
}

/// Undeliverable replies are evidence, not silence — where the kernel lets
/// us have the evidence.
///
/// This used to hold on both platforms, and for the wrong reason: replies
/// were enqueued one per answer, so a flood overflowed our own 64-deep queue
/// and the drops were ours to count. Batching per read fixed that (a
/// well-behaved application was losing answers too), and it moved where the
/// truth lives.
///
/// Now the replies reach the kernel. In raw mode a write into a full
/// terminal input queue **blocks**, on Linux as on macOS, so the replies are
/// visibly stuck in our writer and counted. But how much the queue holds
/// differs: this flood's ~6 KB overflows macOS's, while Linux's raw-mode
/// queue takes 11 KB or more, so there nothing is stuck and nothing is
/// named. (In canonical mode Linux's `n_tty` **discards** what does not fit
/// its 4 KB buffer, and that loss is invisible.) The assertion is scoped to
/// where this flood overflows the queue.
///
/// The trade is deliberate: a diagnosis for a pathological application, in
/// exchange for a well-behaved one actually getting its answers.
#[test]
fn undelivered_replies_are_named_where_the_kernel_makes_them_visible() {
    let mut t = flood().expect("spawn");

    // Let the whole flood land first. The child prints DONE *after* its
    // last query, so once that is on screen the drain has read every
    // reply-generating byte and the queue has long since overflowed. Racing
    // a wall-clock deadline against the flood instead would make this test
    // sensitive to how fast the reader thread happens to be.
    t.wait_until(|s| s.contains("DONE"))
        .expect("the drain kept running");

    let err = t
        .wait_until_for(|s| s.contains("never-appears"), Duration::from_millis(200))
        .expect_err("the predicate can never hold");
    let message = err.to_string();
    // True everywhere: the failure is a timeout carrying the screen, so a CI
    // log shows what the application had managed to do.
    assert!(matches!(err, Error::Timeout { .. }), "got: {err}");
    assert!(
        err.screen().is_some_and(|s| s.contains("DONE")),
        "{message}"
    );

    // True only where this flood fills the queue and blocks the write.
    #[cfg(target_os = "macos")]
    assert!(
        message.contains("not reading its input"),
        "the backlog should be diagnosed: {message}"
    );
}

// Not automated here: that a write into a *full* PTY buffer gives up at
// the terminal's deadline instead of blocking forever. Provoking one
// means getting a kernel to stop absorbing writes, and the platforms
// disagree at every turn — macOS swallows a single 256 KiB write in
// 13ms but blocks on small repeated ones; Linux absorbs far more before
// blocking, and keeps the master writable even after the child is gone.
// Four attempts produced four behaviours and no stable gate, and a
// flaky test for a hang is worse than none: it teaches people to rerun
// CI.
//
// The guarantee itself was verified by hand on both platforms; the
// ubuntu run of this branch printed exactly:
//
//     termlens: failed to send literal text to `/bin/sh -c ...` (the
//     application is not reading its input, and the PTY buffer is full
//     — no progress in 700ms)
//     --- screen ---
//
// The mechanism that produces it — every write acknowledged by the
// writer thread within the terminal's deadline — is exercised by every
// other test in the suite, since all typed input now travels that path.

/// The ordinary case must be untouched: an application that reads its
/// replies still gets every one of them.
#[test]
fn replies_still_reach_an_application_that_reads_them() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "abc",
            "--csi",
            "6n",
            "\nunblocked:",
            "--read",
            "6",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("unblocked:E[1;4R"))?;
    t.send(termlens::Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A send that gives up at the deadline is not withdrawn (#590). The
/// application here sleeps before it reads, so 200,000 bytes fill the
/// buffer and the send fails — and so does the next one, queued behind it.
/// Once the application reads, it receives both, in order. The error says
/// so, because "the application never got these bytes" would be false.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console takes typed input whether or not the program reads it, so no send waits for it (#978)"
)]
fn a_send_that_gives_up_at_the_deadline_is_still_delivered() -> termlens::Result<()> {
    const N: usize = 200_000;
    let count = N.to_string();
    let mut t = common::spawn_emit(
        // The builder's deadline is the send's; every wait below names
        // its own, generous one.
        Terminal::builder().timeout(Duration::from_millis(500)),
        &[
            "--raw-mode",
            "ready",
            "NL",
            "--sleep",
            "2s",
            "--read-count",
            &count,
            "x",
            "NL",
            "--read-count",
            "1",
            "y",
            "NL",
            "--wait",
        ],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    for input in ["x".repeat(N), "y".to_owned()] {
        match t.send_str(&input) {
            Err(Error::Write { what, .. }) => assert!(
                what.contains("stays queued and reaches the application if it reads again"),
                "{what}"
            ),
            other => panic!("the queue is not moving, so the send gives up: {other:?}"),
        }
    }
    // Both arrive, the x's first.
    t.wait_until_for(
        |s| s.contains(&count) && s.text().lines().nth(2) == Some("1"),
        Duration::from_secs(20),
    )?;
    t.send(termlens::Key::Enter)?;
    assert!(t.wait_exit_for(Duration::from_secs(10))?.success());
    Ok(())
}

/// A send to an application that reads, slowly, fails at the deadline
/// saying so and how far it got. The writer wrote a send in one piece, and
/// a write into a PTY says nothing until all of it is in, so an application
/// still taking bytes in at the deadline looked exactly like one that had
/// stopped: the send said "the application is not reading its input". The
/// application here takes 1000 bytes every 20 ms, so 200,000 bytes need
/// four seconds at the least, and the send has two.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console takes typed input whether or not the program reads it, so no send waits for it (#978)"
)]
fn a_send_to_an_application_reading_slowly_says_how_far_it_got() -> termlens::Result<()> {
    const N: usize = 200_000;
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(2)),
        &[
            "--raw-mode",
            "ready",
            "--loop",
            "--skip",
            "1000",
            "--sleep",
            "20ms",
        ],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    match t.send_str(&"x".repeat(N)) {
        Err(Error::Write { what, .. }) => {
            assert!(
                what.contains(
                    "the application is reading its input more slowly than the deadline allows"
                ),
                "{what}"
            );
            let written: usize = what
                .split(&format!(" of {N} bytes were written"))
                .next()
                .and_then(|head| head.rsplit(' ').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("no count of the bytes written: {what}"));
            assert!((1000..N).contains(&written), "{written} of {N}: {what}");
        }
        other => panic!("the application cannot take it all in time: {other:?}"),
    }
    Ok(())
}

/// Why the send of `text` to `app` gave up at `deadline`, as its error says.
#[cfg(unix)]
fn why_a_send_gives_up(app: &[&str], deadline: Duration, text: &str) -> termlens::Result<Box<str>> {
    let mut t = common::spawn_emit(Terminal::builder().timeout(deadline), app)?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    match t.send_str(text) {
        Err(Error::Write { what, .. }) => Ok(what),
        other => panic!("{} bytes cannot all go in: {other:?}", text.len()),
    }
}

/// A send says that the application is not reading whenever it reads
/// nothing, however short the deadline (#919). The input queue takes the
/// first bytes in at once, whoever reads, and with a deadline of 150 ms or
/// less that counted as the application reading, slowly: twenty times in
/// twenty at 50 ms.
#[cfg(unix)]
#[test]
fn a_send_to_an_application_that_never_reads_says_so_at_any_deadline() -> termlens::Result<()> {
    let app = ["--raw-mode", "ready", "--idle"];
    for deadline in [0, 50, 50, 50, 150, 500] {
        let deadline = Duration::from_millis(deadline);
        let what = why_a_send_gives_up(&app, deadline, &"x".repeat(100_000))?;
        assert!(
            what.contains("the application is not reading its input"),
            "{deadline:?}: {what}"
        );
    }
    // Without raw mode, where whole lines wait to be read.
    let what = why_a_send_gives_up(
        &["ready", "--idle"],
        Duration::from_millis(50),
        &"xxxxxxx\r".repeat(20_000),
    )?;
    assert!(
        what.contains("the application is not reading its input"),
        "{what}"
    );
    Ok(())
}

/// A send to an application that reads a byte every millisecond says that
/// it reads slowly (#919). Linux lets a write into a full queue on only once
/// 16 KB or more have been read, so at that rate nothing went in for the
/// last quarter of the wait, and with the default deadline of 5 s ten sends
/// of ten said "not reading its input" of an application that had read 4,700
/// bytes meanwhile. The deadline here is shorter, which is harder: about
/// 1,400 bytes are read in it.
///
/// Linux only: how finely the queue tells what was read is measured there.
#[cfg(target_os = "linux")]
#[test]
fn a_send_to_an_application_reading_a_byte_at_a_time_says_it_is_reading() -> termlens::Result<()> {
    const SLOWLY: &str =
        "the application is reading its input more slowly than the deadline allows";
    let app = ["--raw-mode", "ready", "--sip", "1ms"];
    let what = why_a_send_gives_up(&app, Duration::from_millis(1500), &"x".repeat(100_000))?;
    assert!(what.contains(SLOWLY), "{what}");

    // And one that begins with the queue already full: this first send is
    // about as much as it holds, and is in after a second, or not at all.
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_millis(1500)),
        &app,
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    let _ = t.send_str(&"x".repeat(20_600));
    for text in ["x".repeat(60_000), "x".to_owned()] {
        match t.send_str(&text) {
            Err(Error::Write { what, .. }) => assert!(what.contains(SLOWLY), "{what}"),
            other => panic!("{} bytes cannot all go in: {other:?}", text.len()),
        }
    }
    Ok(())
}

/// A send succeeds as soon as its own bytes are in, whatever is queued
/// behind them (#944). The application asks where the cursor is 4,000 times,
/// which is more answers than the input queue holds, and 20,000 times more
/// while the test's key waits its turn. It then reads the first answers and
/// the key, and nothing else. The writer had the key and the answers behind
/// it in one burst, and told the send only when all of it was out: the send
/// ran out its deadline, and failed, with its key on the screen.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_send_does_not_wait_for_the_replies_behind_it() -> termlens::Result<()> {
    const DEADLINE: Duration = Duration::from_secs(10);
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(DEADLINE),
        &[
            "--raw-mode",
            "--raw",
            r"\{4000 \e[6n}",
            "ready ",
            // The key is typed in here, and waits behind the first answers.
            "--sleep",
            "1s",
            "--raw",
            r"\{10000 \e[6n}",
            "--raw",
            r"\{10000 \e[6n}",
            "--skip",
            // ESC [ 1 ; 1 R, 4,000 times.
            "24000",
            "--read",
            "1",
            "--idle",
        ],
    )?;
    t.wait_until(|s| s.contains("ready"))?;
    let start = Instant::now();
    t.send(termlens::Key::Char('A'))?;
    let took = start.elapsed();
    t.wait_until(|s| s.contains("ready A"))?;
    assert!(
        took < DEADLINE / 2,
        "the key was in long before the send returned, after {took:?}"
    );
    Ok(())
}

/// A send queued behind another says so, and does not claim that the
/// application took none of it in for want of reading (#944). "0 of 1 bytes
/// were written in 1s, and it was still taking them in" said nothing of the
/// 200,000 bytes before it.
#[cfg(unix)]
#[test]
fn a_send_behind_another_says_how_much_is_ahead_of_it() -> termlens::Result<()> {
    const N: usize = 200_000;
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_millis(500)),
        &["--raw-mode", "ready", "--idle"],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    t.send_str(&"x".repeat(N))
        .expect_err("nothing is read, and this is past what the queue holds");
    match t.send(termlens::Key::Enter) {
        Err(Error::Write { what, .. }) => {
            let ahead: usize = what
                .split(" bytes of input queued ahead of them")
                .next()
                .and_then(|head| head.rsplit(' ').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("no count of the bytes ahead: {what}"));
            // All of them on macOS, whose queue is full with the first piece,
            // and a piece counts once it is in.
            assert!((N / 2..=N).contains(&ahead), "{ahead} of {N}: {what}");
        }
        other => panic!("the key waits behind the string: {other:?}"),
    }
    Ok(())
}

/// A wait says that a reply waits behind input the application is reading,
/// and not that the application is not reading (#942). A send that gives up
/// leaves the rest of its bytes queued, and the reply to what the
/// application asks meanwhile comes after them. The send's own error said
/// that the application was reading slowly, and the wait's, right after it,
/// that it was not reading its input, while it read 50 KB.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console takes typed input whether or not the program reads it, so no reply waits for it (#978)"
)]
fn a_reply_behind_a_slow_send_does_not_say_the_application_stopped_reading() -> termlens::Result<()>
{
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(1)),
        &[
            "--raw-mode",
            "ready",
            "--skip",
            "10000",
            "--csi",
            "6n",
            "asked",
            "--loop",
            "--skip",
            "1000",
            "--sleep",
            "20ms",
        ],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    t.send_str(&"x".repeat(300_000))
        .expect_err("a second is enough for a fifth of it");
    t.wait_until_for(|s| s.contains("asked"), Duration::from_secs(10))?;
    // One that a busy machine keeps from reading for half a second is not
    // told from one that has stopped, so it has a few tries.
    let mut said = Vec::new();
    for _ in 0..3 {
        let wait = t
            .wait_until_for(|s| s.contains("never"), Duration::from_millis(500))
            .expect_err("the predicate can never hold")
            .to_string();
        if wait.contains(
            "the application is still reading the input sent to it \
             (1 terminal reply waits behind what it has not read yet)",
        ) {
            assert!(!wait.contains("not reading its input"), "{wait}");
            return Ok(());
        }
        said.push(wait);
    }
    panic!("no wait said that the application reads: {said:#?}");
}

/// An application that asks and never reads the answers is still named as
/// the one not reading (#942): with 30 KB of them, past what any input queue
/// holds, some cannot be delivered.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console takes typed input whether or not the program reads it, so no reply waits for it (#978)"
)]
fn replies_nobody_reads_say_the_application_is_not_reading() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            &r"\e[6n".repeat(5_000),
            "asked",
            "--idle",
        ],
    )?;
    t.wait_until(|s| s.contains("asked"))?;
    let wait = t
        .wait_until_for(|s| s.contains("never"), Duration::from_millis(200))
        .expect_err("the predicate can never hold")
        .to_string();
    assert!(
        wait.contains("the application is not reading its input (")
            && wait.contains(" terminal replies could not be delivered)"),
        "{wait}"
    );
    Ok(())
}

/// A send blocked on a full input queue ends when the application exits,
/// and says so (#770). The write was waited for in one piece, and Linux
/// does not wake a master write when the other side closes, so the send
/// waited out the whole deadline and then reported "the application is not
/// reading its input … reaches the application if it reads again" about an
/// application that was gone. macOS fails such a write with EIO instead,
/// which said nothing of the exit either.
///
/// The application reads one byte of what is typed and exits with the rest
/// unread, so the send is under way when it goes, and a mebibyte is past
/// what either kernel's input queue holds: the write cannot finish.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console goes on taking typed input once the program has ended, so the send can finish before anybody notices the end (#978)"
)]
fn a_send_blocked_on_a_full_queue_ends_when_the_application_exits() -> termlens::Result<()> {
    const N: usize = 1 << 20;
    // The deadline the send must not wait out; the waits name their own.
    const DEADLINE: Duration = Duration::from_secs(20);
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(DEADLINE),
        &["--raw-mode", "ready", "--skip", "1"],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    let start = Instant::now();
    let sent = t.send_str(&"x".repeat(N));
    let took = start.elapsed();
    match sent {
        Err(Error::Write { what, .. }) => assert!(
            what.contains(&format!(
                "the program has ended: exit code 0; this write of {N} bytes had not finished"
            )),
            "{what}"
        ),
        other => panic!("the application exited mid-send: {other:?}"),
    }
    assert!(
        took < DEADLINE / 2,
        "the send outlived the application by {took:?}, near its {DEADLINE:?} deadline"
    );
    // The next one is refused at once, as it was.
    match t.send_str("y") {
        Err(Error::Write { what, .. }) => assert!(
            what.contains(": the program has ended: exit code 0 ("),
            "{what}"
        ),
        other => panic!("the terminal is closed: {other:?}"),
    }
    Ok(())
}

/// A zero deadline does not make a send to an application that is reading
/// fail (#632). Every send waited for the writer thread's acknowledgement
/// for exactly the deadline, so with `Duration::ZERO` each one failed,
/// blaming a full buffer, while the application got every byte. The
/// acknowledgement now has a floor, and a full buffer is claimed only when a
/// write is seen blocked.
#[test]
fn a_zero_timeout_send_to_a_reading_application_succeeds() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        // The deadline under test is the send's; every wait names its own.
        Terminal::builder().timeout(Duration::ZERO),
        &["--raw-mode", "ready", "NL", "--echo"],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    for n in 1..=10 {
        t.send_str(&format!("line-{n}\r"))?;
    }
    // Windows' own console can keep the last of several inputs back until
    // more is typed (#978), and this is not it.
    t.send(Key::Enter)?;
    t.wait_until_for(|s| s.contains("line-10"), Duration::from_secs(10))?;
    Ok(())
}

/// On Windows a send has a deadline too (#771). There the master cannot
/// be duplicated, so no writer thread was started: a send wrote on the test
/// thread, under the lock the reader writes query replies under, with no
/// deadline at all. Whether ConPTY's input pipe ever fills, so that the
/// write blocks, nobody had measured; this asks it with an application that
/// never reads, and a watchdog, so that a write that never returns fails
/// here instead of holding the CI job to its own limit.
///
/// The measurement goes straight to stderr, past the test harness's
/// capture, so that the `windows` workflow's log records it whether this
/// passes or not.
#[cfg(windows)]
#[test]
fn a_send_to_an_application_that_never_reads_returns_by_its_deadline() -> termlens::Result<()> {
    use std::io::Write as _;
    use std::sync::mpsc;

    const SIZE: usize = 64 << 20;
    // The send's deadline, which the rustdoc promises it keeps.
    const DEADLINE: Duration = Duration::from_secs(1);
    // Far past that deadline: only a send that is not coming back reaches it.
    const WATCHDOG: Duration = Duration::from_secs(20);

    let mut t = common::spawn_emit(
        Terminal::builder().timeout(DEADLINE),
        &["ready", "--sleep", "60s"],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    let (sent_tx, sent) = mpsc::channel();
    let (dropped_tx, dropped) = mpsc::channel();
    std::thread::spawn(move || {
        let start = Instant::now();
        let outcome = t.send_str(&"x".repeat(SIZE));
        let _ = sent_tx.send((start.elapsed(), outcome));
        let start = Instant::now();
        drop(t);
        let _ = dropped_tx.send(start.elapsed());
    });
    let (took, outcome) = match sent.recv_timeout(WATCHDOG) {
        Ok(sent) => sent,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!(
            "send_str of {SIZE} bytes to a program that never reads, with a {DEADLINE:?} \
             deadline, did not return in {WATCHDOG:?}: the send has no deadline (#771)"
        ),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("the send panicked; see above"),
    };
    let summary = match &outcome {
        Ok(()) => "Ok".to_owned(),
        Err(e) => e.to_string().lines().next().unwrap_or_default().to_owned(),
    };
    let _ = writeln!(
        std::io::stderr(),
        "#771 measurement: send_str({SIZE} bytes), deadline {DEADLINE:?}: {summary} after {took:?}"
    );
    match dropped.recv_timeout(WATCHDOG) {
        Ok(took) => {
            let _ = writeln!(std::io::stderr(), "#771 measurement: drop took {took:?}");
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!("dropping the terminal after the send did not return in {WATCHDOG:?}")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("the drop panicked; see above"),
    }
    match outcome {
        // ConPTY took everything: the write never had to give up.
        Ok(()) => {}
        // ConPTY was still taking bytes in, from a program that never
        // reads: 803,840 of them in a 1 s deadline when the writer first
        // wrote 1 KiB at a time. There that says nothing about the
        // program, and the error must not say it is reading, slowly.
        Err(Error::Write { what, .. }) if what.contains("still going in") => assert!(
            what.contains("does not tell an application reading slowly from one that stopped")
                && !what.contains("is reading its input"),
            "{what}"
        ),
        Err(Error::Write { what, .. }) => assert!(what.contains("not reading its input"), "{what}"),
        Err(other) => panic!("a send that cannot be written fails as Error::Write: {other}"),
    }
    // The send returns within a slice of its deadline, whatever the writer
    // thread is doing. Ten deadlines leave a loaded runner room, and still
    // fail a write that was merely slow, made on this thread as it was.
    assert!(
        took < DEADLINE * 10,
        "the send took {took:?} against a {DEADLINE:?} deadline"
    );
    Ok(())
}

/// A timeout names the input the application left unread (#790). An
/// application that has stopped reading looks, in the timeout's screen,
/// like one that read a key and drew nothing for it; one outside suite
/// blamed termlens for keys that sat in the terminal's input queue behind
/// a stalled read. The count is the slave's: in raw mode, the mode a TUI
/// runs in, every byte sent, up to what the line discipline's read buffer
/// holds (the next test); in canonical mode the complete lines, since a
/// line still waiting for its Enter cannot be read yet.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console takes typed input whether or not the program reads it, so nothing counts what is unread (#978)"
)]
fn a_timeout_names_the_input_the_application_left_unread() -> termlens::Result<()> {
    // Each wait below must expire, so each names its own short deadline;
    // the markers before them get the builder's generous one.
    const EXPIRES: Duration = Duration::from_millis(500);
    let builder = || {
        Terminal::builder()
            .size(80, 6)
            .timeout(Duration::from_secs(10))
    };
    let expire = |t: &mut Terminal| match t.wait_until_for(|s| s.contains("never drawn"), EXPIRES) {
        Err(err @ Error::Timeout { .. }) => err.to_string(),
        other => panic!("nothing draws it, so the wait expires: {other:?}"),
    };
    let names = |message: &str, bytes: usize| {
        let note = format!("the application left {bytes} bytes of input unread");
        assert!(message.contains(&note), "no `{note}` in: {message}");
    };

    // `--idle` never reads its input.
    let mut raw = common::spawn_emit(builder(), &["--raw-mode", "READY", "--idle"])?;
    raw.wait_until(|s| s.contains("READY"))?;
    raw.send_str(&"x".repeat(100))?;
    names(&expire(&mut raw), 100);
    // Counting opened the slave and closed it again. The master must still
    // see the EOF of an exit, which is how every exit is read; a slave
    // descriptor left open would hold it off, and this wait would time out.
    // (`signal` is Unix-only; the test is ignored on Windows.)
    #[cfg(unix)]
    {
        raw.signal(termlens::Signal::Term)?;
        raw.wait_exit()?;
        match raw.wait_until_for(|s| s.contains("never drawn"), Duration::from_secs(10)) {
            Err(Error::Eof { .. }) => {}
            other => panic!("the program exited, so the wait ends at EOF: {other:?}"),
        }
    }

    let mut cooked = common::spawn_emit(builder(), &["READY", "--idle"])?;
    cooked.wait_until(|s| s.contains("READY"))?;
    cooked.send_str("abc")?;
    let partial = expire(&mut cooked);
    assert!(
        !partial.contains("input unread"),
        "a line without its end is not readable yet: {partial}"
    );
    cooked.send_str("\n")?;
    names(&expire(&mut cooked), 4);
    Ok(())
}

/// At what the line discipline's read buffer holds, the count is a floor,
/// and the note says so (#790). Linux's n_tty keeps 4,095 bytes where a
/// read can take them, and the slave's `FIONREAD` counts those alone; what a
/// raw-mode program left past them waits in the kernel too. 5,000 bytes,
/// every one taken by the kernel, were noted as "the application left 4095
/// bytes of input unread", as if that were all of them.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the 4,095-byte read buffer counted here is Linux's n_tty, and only Linux is measured past it; a Windows console takes typed input whether or not the program reads it (#790)"
)]
fn input_past_the_line_discipline_s_buffer_is_noted_as_at_least() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(80, 6)
            .timeout(Duration::from_secs(10)),
        &["--raw-mode", "READY", "--idle"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    t.send_str(&"x".repeat(5000))?;
    match t.wait_until_for(|s| s.contains("never drawn"), Duration::from_millis(500)) {
        Err(err @ Error::Timeout { .. }) => {
            let message = err.to_string();
            let note = "the application left at least 4095 bytes of input unread";
            assert!(message.contains(note), "no `{note}` in: {message}");
        }
        other => panic!("nothing draws it, so the wait expires: {other:?}"),
    }
    Ok(())
}
