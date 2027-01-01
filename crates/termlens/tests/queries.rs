//! The query responder: capability-probing apps get real answers instead
//! of hanging, and whatever stays unanswered is named in timeout errors.
//!
//! Each program here genuinely BLOCKS on the terminal's reply — `--read N`
//! reads exactly the reply bytes, in raw mode so the line discipline
//! neither echoes them nor holds them for a newline — then prints a marker
//! the test waits for. The marker appearing proves the app was unblocked,
//! and the reply is on the grid with ESC drawn as `E` and BEL as `G`.

use std::time::{Duration, Instant};

use termlens::{Error, Key, Terminal};

mod common;

/// The `emit` fixture with the timeout the test names; steps are documented
/// in `fixtures/emit/src/main.rs`.
fn emit(timeout: Duration, steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(Terminal::builder().timeout(timeout), steps)
}

/// A program that asks and reads the answer, ten seconds to do it in.
fn probe(steps: &[&str]) -> termlens::Result<Terminal> {
    emit(Duration::from_secs(10), steps)
}

/// A program that is *alive* and then blocks on a query nobody answers,
/// for the tests whose subject is the timeout that follows.
///
/// The short deadline those tests need belongs on the wait that must
/// expire and nowhere else — the split `probe` and
/// `a_query_the_app_moved_past_is_context_not_a_cause` already make. Put
/// on the first wait, it also had to cover the spawn, and on a loaded
/// Windows runner ConPTY holds the child through its startup handshake for
/// longer than 500 ms: the stress workflow saw four of these time out with
/// an **empty grid**, no query yet on the wire for the error to name
/// (#360). So the child prints `READY` first and this waits for it with a
/// generous deadline; the query follows in the next write, microseconds
/// later once the process is running, and the caller's own short wait then
/// expires for the reason the test is about.
///
/// `READY` comes *before* the query on purpose: output after an unanswered
/// probe is what turns the diagnosis from "cause" into "context", and
/// these tests assert the cause.
fn alive_then_blocked(builder: termlens::TerminalBuilder, query: &[&str]) -> Terminal {
    let mut steps = vec!["READY"];
    steps.extend_from_slice(query);
    let mut t = common::spawn_emit(builder, &steps).unwrap();
    t.wait_until_for(|s| s.contains("READY"), Duration::from_secs(30))
        .unwrap();
    t
}

/// The wait that must expire, repeated until its message names every
/// query in `needles` or a 30 s budget runs out — then the last message,
/// for the assertion to fail on.
///
/// The marker proves the child is running; it cannot prove that a query
/// written *after* it has been read. On a loaded Windows runner it
/// sometimes had not: the short wait expired first and its message named
/// no query (#445, three stress dispatches). A second marker after the
/// query is not the fix — output after an unanswered probe turns the
/// diagnosis from cause into context, which is the thing these tests
/// assert is *not* happening (CONTRIBUTING §3). So the short wait — the
/// one that must expire, and still the only short deadline — is repeated:
/// one iteration on a quiet machine, a few where the bytes have not
/// crossed ConPTY yet. Nothing about the assertion loosens, and the
/// budget is bounded, so a query that never registers still fails.
fn expire_until_named(needles: &[&str], mut expire: impl FnMut() -> String) -> String {
    let budget = Instant::now() + Duration::from_secs(30);
    loop {
        let msg = expire();
        if needles.iter().all(|n| msg.contains(n)) || Instant::now() >= budget {
            return msg;
        }
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn cursor_position_reports_the_position_at_the_query() -> termlens::Result<()> {
    // After printing "abc" the cursor sits at row 1, col 4 (1-based on the
    // wire); the CPR reply is exactly 6 bytes: ESC [ 1 ; 4 R.
    let mut t = probe(&[
        "--raw-mode",
        "abc",
        "--csi",
        "6n",
        "\nunblocked:",
        "--read",
        "6",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("unblocked:E[1;4R"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn cursor_position_at_the_right_margin_reports_the_last_column() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(10, 3)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "0123456789",
            "--csi",
            "6n",
            "\nunblocked:",
            "--read",
            "7",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("unblocked:") && s.contains("E[1;10R"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn device_attribute_probes_are_unblocked() -> termlens::Result<()> {
    // DA1 reply is ESC [ ? 6 2 ; 2 2 c = 9 bytes. This is also the exact
    // pattern kitty-protocol probes rely on: the DA1 answer arriving tells
    // the app "no kitty support", exactly like a real non-kitty terminal.
    let mut t = probe(&[
        "--raw-mode",
        "--csi",
        "c",
        "unblocked:",
        "--read",
        "9",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("unblocked:E[?62;22c"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// xterm answers each `?` in an `OSC 10`–`19` list, for the code it
/// stands at (`ChangeColorsRequest`, misc.c 3662), and `ESC Z` (DECID) as
/// DA1 (charproc.c 4096). termlens answers the foreground and background
/// wherever they stand in such a list, and `ESC Z`; each went unanswered
/// and unnamed, so a program blocked on one waited out the test's timeout
/// with no diagnosis (#833). The replies come in the order asked.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn colour_lists_and_decid_are_answered() -> termlens::Result<()> {
    // Three OSC replies of 24 bytes each, and DA1's 10: 82 bytes.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(120, 4)
            .timeout(Duration::from_secs(10))
            .foreground_rgb(0xcd, 0xd6, 0xf4)
            .background_rgb(0x1e, 0x1e, 0x2e),
        &[
            "--raw-mode",
            "--raw",
            r"\e]10;?;?\a\e]10;?;rgb:ff/00/00\e\\\eZ",
            "got:",
            "--read",
            "82",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(
        t.screen().row_text(0).trim_end(),
        "got:E]10;rgb:cdcd/d6d6/f4f4GE]11;rgb:1e1e/1e1e/2e2eG\
         E]10;rgb:cdcd/d6d6/f4f4E\\E[?62;22c DONE"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The dynamic colours termlens does not hold are named in the timeout,
/// on their own and after the ones it answers in the same list (#833);
/// `OSC 12 ; ?` was named before and still is.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn colour_queries_termlens_cannot_answer_are_named() {
    for (query, shape) in [
        (r"\e]12;?\a", "^[]12;?"),
        (r"\e]17;?\a", "^[]17;?"),
        (r"\e]13;?;?\a", "^[]13;?;?"),
        (r"\e]11;?;?\a", "^[]11;?;?"),
    ] {
        let mut t = alive_then_blocked(
            Terminal::builder().timeout(Duration::from_millis(400)),
            &["--raw", query, "--wait", "never"],
        );
        let msg = expire_until_named(&[shape], || {
            t.wait_until(|s| s.contains("never"))
                .unwrap_err()
                .to_string()
        });
        assert!(msg.contains(shape), "{query} not named in: {msg}");
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn background_color_query_gets_the_configured_answer() -> termlens::Result<()> {
    // OSC 11 reply: ESC ] 1 1 ; rgb:1e1e/1e1e/2e2e BEL = 24 bytes.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .timeout(Duration::from_secs(10))
            .background_rgb(0x1e, 0x1e, 0x2e),
        &[
            "--raw-mode",
            "--raw",
            r"\e]11;?\a",
            "unblocked:",
            "--read",
            "24",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("unblocked:E]11;rgb:1e1e/1e1e/2e2eG"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn foreground_color_query_gets_the_configured_answer() -> termlens::Result<()> {
    // OSC 10 reply: ESC ] 1 0 ; rgb:cdcd/d6d6/f4f4 BEL = 24 bytes.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .timeout(Duration::from_secs(10))
            .foreground_rgb(0xcd, 0xd6, 0xf4),
        &[
            "--raw-mode",
            "--raw",
            r"\e]10;?\a",
            "unblocked:",
            "--read",
            "24",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("unblocked:E]10;rgb:cdcd/d6d6/f4f4G"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn text_area_size_reports_the_real_grid() -> termlens::Result<()> {
    // XTWINOPS 18 reply: ESC [ 8 ; 24 ; 80 t = 10 bytes.
    let mut t = probe(&[
        "--raw-mode",
        "--csi",
        "18t",
        "unblocked:",
        "--read",
        "10",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("unblocked:E[8;24;80t"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// xterm reads a request by its first parameter and ignores the rest, and
/// so does the responder: each of these got no reply (#957).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_request_with_a_parameter_too_many_is_answered() -> termlens::Result<()> {
    let mut t = probe(&[
        "--raw-mode",
        "abc",
        "--raw",
        r"\e[6;1n\e[?6;1n\e[5;1n\e[?25;1$p\e[18;1t",
        // ESC[1;4R  ESC[?1;4R  ESC[0n  ESC[?25;1$y  ESC[8;24;80t:
        // 6 + 7 + 4 + 9 + 10 = 36 bytes.
        "\ngot:",
        "--read",
        "36",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("got:E[1;4RE[?1;4RE[0nE[?25;1$yE[8;24;80t"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn unanswerable_queries_turn_timeouts_into_diagnoses() {
    // CSI 14 t (pixel size) is recognized as a question termlens cannot
    // answer; the app blocks, and the timeout error names the query.
    let mut t = alive_then_blocked(
        Terminal::builder().timeout(Duration::from_millis(500)),
        &["--csi", "14t", "--wait", "never"],
    );
    let msg = expire_until_named(&["^[[14t"], || {
        t.wait_until(|s| s.contains("never"))
            .unwrap_err()
            .to_string()
    });
    assert!(msg.contains("^[[14t"), "query not named in: {msg}");
    assert!(msg.contains("received no answer"), "no diagnosis in: {msg}");
    // Drop kills the blocked child.
}

/// Off Windows only, and for a reason that only showed once the test had
/// something to render. ConPTY opens every child with a handshake to its
/// host that includes a DSR `6n`, and holds the child's output until it is
/// answered (`timeouts.rs` records the same fact). With the responder off
/// nothing answers it, so not a byte the child writes ever reaches the
/// grid: the stress workflow saw `READY` fail to appear in 30 s on all five
/// Windows shards, deterministically, with `^[[6n` the query named as
/// unanswered — ConPTY's, not the child's. Before the marker, the test
/// passed there by that coincidence: the 500 ms wait timed out on an empty
/// grid and the error named a `6n` the child never sent. What the test is
/// about — the *child's* query going unanswered because the responder is
/// off — cannot be observed under ConPTY at all.
#[test]
#[cfg_attr(
    windows,
    ignore = "with answer_queries(false) ConPTY's own startup 6n goes unanswered and it holds every byte of the child's output, so nothing can be observed (#149)"
)]
fn the_responder_can_be_disabled_and_says_what_went_unanswered() {
    let mut t = alive_then_blocked(
        Terminal::builder()
            .timeout(Duration::from_millis(500))
            .answer_queries(false),
        &["--csi", "6n", "--wait", "never"],
    );
    let msg = expire_until_named(&["^[[6n"], || {
        let err = t.wait_until(|s| s.contains("never")).unwrap_err();
        assert!(matches!(err, Error::Timeout { .. }), "{err}");
        err.to_string()
    });
    assert!(msg.contains("^[[6n"), "query not named in: {msg}");
}

/// The diagnosis must not outlive the situation it describes. An app
/// that probes, is answered nothing, and carries on producing output was
/// plainly not blocked on that probe — a later, unrelated timeout must
/// not blame it.
#[test]
fn a_query_the_app_moved_past_is_context_not_a_cause() {
    // Ten seconds, not the 400ms the timeout below wants: the wait that must
    // *succeed* is racing a spawn plus the fixture's deliberate 200ms pause,
    // and a 400ms budget for both lost that race on a loaded macOS runner at
    // four threads (found by the stress workflow). A short deadline belongs
    // on the wait that must expire, and nowhere else — the same split
    // `probe` already makes.
    let mut t = emit(
        Duration::from_secs(10),
        // Probes kitty (deliberately unanswered), does NOT block on a
        // reply, prints, then sits in a normal read. The pause forces the
        // output into a *later read* than the probe — output batched into
        // the same write is deliberately not treated as progress, since
        // the emulator stops at the query byte and consumes the rest of
        // that same chunk regardless of what the application is doing.
        &["--csi", "?u", "--sleep", "200ms", "ready\n", "--wait"],
    )
    .unwrap();
    t.wait_until(|s| s.contains("ready")).unwrap();

    let err = t
        .wait_until_for(|s| s.contains("never-appears"), Duration::from_millis(400))
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("^[[?u"),
        "the query is still worth naming: {msg}"
    );
    assert!(
        !msg.contains("this is the cause"),
        "the app moved past the probe — no causal claim belongs here: {msg}"
    );
    assert!(
        msg.contains("produced output afterwards"),
        "the note should say why it is only context: {msg}"
    );
}

/// Eight unanswered DSRs, output, then `CSI > q`, which the application
/// blocks on. The record keeps eight shapes, so the ninth was "and 1 more"
/// and the verdict came from the eight the application had moved past:
/// the query blocking it was hidden, and the note said the queries were
/// probably not the cause (#690). The most recent is named, and decides.
///
/// Deterministic however the reads fall: if the DSRs and `READY` share a
/// read with `CSI > q`, all nine are the cause, and `^[[>q` is still named.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn the_query_after_the_last_output_is_named_as_the_cause() {
    let mut steps = Vec::new();
    for n in [
        "?15n", "?25n", "?26n", "?53n", "?55n", "?56n", "?62n", "?63n",
    ] {
        steps.extend(["--csi", n]);
    }
    // The pause puts `READY` in a later read than the DSRs, as in the
    // issue's program; the test does not depend on it (see above).
    steps.extend([
        "--sleep", "200ms", "READY", "--csi", ">q", "--wait", "never",
    ]);
    let mut t = emit(Duration::from_secs(30), &steps).unwrap();
    t.wait_until(|s| s.contains("READY")).unwrap();
    let msg = expire_until_named(&["^[[>q"], || {
        t.wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
            .unwrap_err()
            .to_string()
    });
    assert!(msg.contains("^[[>q"), "the blocking query is named: {msg}");
    assert!(msg.contains("this is the cause"), "{msg}");
    assert!(!msg.contains("probably not"), "{msg}");
    assert!(
        !msg.contains("more)"),
        "no shape is hidden in a count: {msg}"
    );
}

/// XTSMGRAPHICS is a question, and one a sixel program asks right after
/// DA1 claims sixel — so with `Graphics::Sixel` declared, a program blocked
/// on its answer must be named, as LIMITATIONS promises. It was not
/// recognised, and the timeout said only that time ran out (#641).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_sixel_geometry_query_is_named_when_it_goes_unanswered() {
    let mut t = alive_then_blocked(
        Terminal::builder()
            .graphics(termlens::Graphics::Sixel)
            .timeout(Duration::from_secs(10)),
        &["--csi", "?2;1;0S", "--wait", "never"],
    );
    let msg = expire_until_named(&["^[[?2;1;0S"], || {
        t.wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
            .unwrap_err()
            .to_string()
    });
    assert!(
        msg.contains("queried the terminal (^[[?2;1;0S)"),
        "the blocking query is not named: {msg}"
    );
    // Named as a question, not listed as a sequence nobody honoured.
    assert!(t.screen().unsupported().is_empty(), "{}", t.screen());
}

/// kitty answers a transmission that names an image (`i=9;OK`) unless
/// `q=` asks for quiet. That `OK` says the image loaded, which termlens
/// cannot know, so it sends nothing — and an application waiting for the
/// reply is named, as one blocked on an unanswered query is (#680). The one
/// that asked for quiet is not: kitty would have sent it nothing either.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_kitty_transmission_waiting_for_its_reply_is_named() {
    let mut t = alive_then_blocked(
        Terminal::builder()
            .graphics(termlens::Graphics::Kitty)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e_Gi=8,q=2,a=T,f=24,s=1,v=1;QUJD\e\\\e_Gi=9,a=T,f=24,s=1,v=1;QUJD\e\\",
            "--wait",
            "never",
        ],
    );
    let msg = expire_until_named(&["^[_Gi=9"], || {
        t.wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
            .unwrap_err()
            .to_string()
    });
    assert!(
        msg.contains("queried the terminal (^[_Gi=9,a=T,f=24,s=1,v=1;)"),
        "the transmission waiting for its reply is not named: {msg}"
    );
    assert!(!msg.contains("^[_Gi=8"), "the quiet one is named: {msg}");
    // Both still captured.
    assert_eq!(t.screen().graphics().kitty(), 2, "{}", t.screen());
}

/// A chunked upload whose middle chunk asks for quiet is not named (#758):
/// kitty copies the nonzero `q=` of every chunk onto the command that
/// started the load, so the upload's last chunk is answered with nothing.
/// The chunks are three writes 200 ms apart, as a program streaming an
/// image sends them. A transmission after them that waits for its `OK` is
/// named, so the note is known to have been written after all three.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_chunked_upload_quieted_in_its_middle_chunk_is_not_named() {
    let mut t = alive_then_blocked(
        Terminal::builder()
            .graphics(termlens::Graphics::Kitty)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e_Gi=5,a=T,f=24,s=3,v=1,m=1;AAAA\e\\",
            "--sleep",
            "200ms",
            "--raw",
            r"\e_Gm=1,q=1;AAAA\e\\",
            "--sleep",
            "200ms",
            "--raw",
            r"\e_Gm=0;AAAA\e\\",
            "--raw",
            r"\e_Gi=9,a=T,f=24,s=1,v=1;QUJD\e\\",
            "--wait",
            "never",
        ],
    );
    let msg = expire_until_named(&["^[_Gi=9"], || {
        t.wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
            .unwrap_err()
            .to_string()
    });
    assert!(
        !msg.contains("^[_Gi=5"),
        "the quieted upload is named: {msg}"
    );
    assert!(
        msg.contains("queried the terminal (^[_Gi=9,a=T,f=24,s=1,v=1;)"),
        "the transmission waiting for its reply is not named: {msg}"
    );
    // Both still captured, the upload as one image.
    assert_eq!(t.screen().graphics().kitty(), 2, "{}", t.screen());
}

/// Every unanswered query is named, not just the most recent one.
#[test]
fn all_unanswered_queries_are_named() {
    let mut t = alive_then_blocked(
        Terminal::builder().timeout(Duration::from_millis(400)),
        &["--raw", r"\e[?u\e[14t", "--wait", "never"],
    );
    let msg = expire_until_named(&["^[[?u", "^[[14t"], || {
        t.wait_until(|s| s.contains("never"))
            .unwrap_err()
            .to_string()
    });
    assert!(msg.contains("^[[?u"), "first query missing from: {msg}");
    assert!(msg.contains("^[[14t"), "second query missing from: {msg}");
}

/// A question that termlens has no table entry for is named as well, while
/// the program waits for its answer: nobody carried the sequence out, and it
/// is the last thing the program wrote (#993). The six are the issue's; one
/// is asked with text before it in the same write, and one is spelled
/// otherwise than the record of unsupported sequences lists it.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_question_termlens_does_not_know_is_named_while_the_program_waits() {
    std::thread::scope(|scope| {
        for (question, listed) in [
            (r"\e[?4m", "^[[?4m"),
            (r"\e[0x", "^[[x"),
            (r"and \e[1$w", "^[[1$w"),
            (r"\x05", "^E"),
            (r"\e]21;foreground=?\a", "^[]21;foreground=?"),
            (r"\e]1337;ReportCellSize\e\\", "^[]1337;ReportCellSize"),
        ] {
            scope.spawn(move || {
                let mut t = alive_then_blocked(
                    Terminal::builder().timeout(Duration::from_secs(10)),
                    &["--raw", question, "--wait", "never"],
                );
                let msg = expire_until_named(&[listed], || {
                    t.wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
                        .unwrap_err()
                        .to_string()
                });
                assert!(
                    msg.contains(&format!(
                        " — note: the last thing the application wrote was `{listed}`, which \
                         termlens does not carry out; if it waits for an answer to that, none \
                         will come"
                    )),
                    "{question} is not named: {msg}"
                );
                t.send(Key::Enter).unwrap();
                t.wait_until(|s| s.contains("never")).unwrap();
            });
        }
    });
}

/// A program that goes on after such a sequence does not wait for an answer
/// to it, whether the rest came in the same write or later, and neither does
/// one whose question termlens knows, which the older note names.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_program_that_goes_on_is_not_said_to_wait_for_an_answer() {
    std::thread::scope(|scope| {
        for steps in [
            &["--raw", r"\e[?4mDONE", "--wait"][..],
            &["--raw", r"\e[?4m", "--sleep", "100ms", "DONE", "--wait"],
            &["--raw", r"\e[?4m\e[>qDONE", "--wait"],
        ] {
            scope.spawn(move || {
                let mut t = probe(steps).unwrap();
                t.wait_until(|s| s.contains("DONE")).unwrap();
                assert!(t.screen().unsupported().contains("^[[?4m"));
                let msg = t
                    .wait_until_for(|s| s.contains("never"), Duration::from_millis(400))
                    .unwrap_err()
                    .to_string();
                assert!(!msg.contains("the last thing"), "{steps:?}: {msg}");
            });
        }
    });
}

/// `wait_frame` used to build its message from its own strings and never
/// surface the note — the worst place to withhold it, since an app
/// blocked on a probe never reaches its first repaint and the message
/// then blames the app for not emitting frames.
#[test]
fn wait_frame_timeouts_carry_the_query_note() {
    let mut t = alive_then_blocked(
        Terminal::builder().timeout(Duration::from_millis(400)),
        &["--csi", "14t", "--wait", "never"],
    );
    let msg = expire_until_named(&["^[[14t"], || {
        t.wait_frame(|s| s.contains("never"))
            .unwrap_err()
            .to_string()
    });
    assert!(
        msg.contains("^[[14t") && msg.contains("received no answer"),
        "wait_frame withheld the diagnosis: {msg}"
    );
}

/// The payoff of answering DECRQM: an application that *probes* before
/// using synchronized output can turn it on against termlens — so
/// `wait_frame` works against a program nobody modified for us.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn an_app_that_probes_for_synchronized_output_gets_it() -> termlens::Result<()> {
    let mut t = probe(&[
        // Ask "is mode 2026 supported?" and put the DECRPM reply on row 1,
        // where the frame's `CSI H` will not paint over it.
        "--raw-mode",
        "--csi",
        "?2026$p",
        "\nreply:",
        "--read",
        "11",
        // Then bracket the repaint, exactly as a real app would.
        "--raw",
        r"\e[?2026h\e[HPROBED FRAME\e[?2026l",
        "--wait",
    ])?;

    // A terminal that does not recognize the mode answers `;0$y`; the
    // frame is asserted together with the reply that licensed it, so a
    // regression to "unrecognized" fails here rather than passing quietly.
    t.wait_frame(|s| s.contains("PROBED FRAME") && s.contains("reply:E[?2026;2$y"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The reply must be truthful, not merely present: a mode we do not
/// track exactly is reported as "not recognized" rather than guessed.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn mode_reports_are_truthful() -> termlens::Result<()> {
    let mut t = probe(&[
        "--raw-mode",
        "--csi",
        "?2004h",
        // 2004 was just set -> `;1$y`; 1 (DECCKM) is untouched -> `;2$y`;
        // 69 (left and right margins) is not tracked at all -> `;0$y`; 12
        // (cursor blink) was set by the DECSCUSR -> `;1$y`; 7 (line wrap) was
        // just reset -> `;2$y`.
        "--raw",
        r"\e[?2004$p\e[?1$p\e[?69$p\e[5 q\e[?12$p\e[?7l\e[?7$p",
        // The five replies are 11 + 8 + 9 + 9 + 8 = 45 bytes:
        // ESC[?2004;1$y  ESC[?1;2$y  ESC[?69;0$y  ESC[?12;1$y  ESC[?7;2$y
        "got:",
        "--read",
        "45",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let row = t.screen().row_text(0);
    assert!(row.contains("E[?2004;1$y"), "2004 should be set: {row}");
    assert!(row.contains("E[?1;2$y"), "DECCKM should be reset: {row}");
    assert!(row.contains("E[?69;0$y"), "69 is not tracked: {row}");
    assert!(row.contains("E[?12;1$y"), "the cursor blinks: {row}");
    assert!(row.contains("E[?7;2$y"), "line wrap should be reset: {row}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// ANSI-mode DECRQM (`CSI Ps $ p`) is answered, as xterm's `do_ansi_rqm`
/// answers it (misc.c 5408): insert and new line mode from the state
/// termlens keeps, SRM as termlens carries it out, set, and GATM
/// "permanently reset". It got no reply, and a program that asked waited
/// out its own timeout (#830), and then every mode but insert mode was
/// "not recognized". Origin mode, which termlens follows per screen, is
/// reported from that, where it was "not recognized" (#830).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn ansi_decrqm_and_origin_mode_are_answered() -> termlens::Result<()> {
    let mut t = probe(&[
        "--raw-mode",
        "--raw",
        r"\e[4h\e[?6h\e[4$p\e[?6$p\e[20$p\e[12$p\e[1$p\e[4l\e[?6l\e[4$p\e[?6$p",
        "--raw",
        r"\e[20h\e[20$p\e[20l",
        // ESC[4;1$y  ESC[?6;1$y  ESC[20;2$y  ESC[12;1$y  ESC[1;4$y
        // ESC[4;2$y  ESC[?6;2$y  ESC[20;1$y: 7 + 8 + 8 + 8 + 7 + 7 + 8 + 8
        // = 61 bytes.
        "got:",
        "--read",
        "61",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let row = t.screen().row_text(0);
    assert_eq!(
        row.trim_end(),
        "got:E[4;1$yE[?6;1$yE[20;2$yE[12;1$yE[1;4$yE[4;2$yE[?6;2$yE[20;1$y DONE"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A program that asks for the modes of the alternate screen learns which
/// screen is up, by each of their names. Asked for 1048, xterm says whether a
/// cursor is saved, and there is one at all times.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn decrqm_for_the_alternate_screen_is_answered() -> termlens::Result<()> {
    let mut t = probe(&[
        "--raw-mode",
        "--raw",
        r"\e[?1047$p\e[?1048$p\e[?1047h\e[?1047$p\e[?1049$p\e[?1048$p\e[?1047l\e[?1047$p",
        // Six answers of 11 bytes each, such as ESC[?1047;2$y.
        "got:",
        "--read",
        "66",
        " DONE",
        "--wait",
    ])?;
    let s = t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(
        s.row_text(0).trim_end(),
        "got:E[?1047;2$yE[?1048;1$yE[?1047;1$yE[?1049;1$yE[?1048;1$yE[?1047;2$y DONE"
    );
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The families we recognize but cannot answer are now named in the
/// timeout instead of hanging silently. XTGETXRES, which asks for the value
/// of an X resource, was named nowhere (#934).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn decrqss_and_palette_queries_are_named() {
    for (label, query, shape) in [
        ("DECRQSS", r"\eP$qm\e\\", "^[P$qm"),
        ("XTGETXRES", r"\eP+Q616c74\e\\", "^[P+Q616c74"),
        ("OSC 4", r"\e]4;1;?\a", "^[]4;1;?"),
        ("XTVERSION", r"\e[>q", "^[[>q"),
    ] {
        let mut t = alive_then_blocked(
            Terminal::builder().timeout(Duration::from_millis(400)),
            &["--raw", query, "--wait", "never"],
        );
        let msg = expire_until_named(&[shape], || {
            t.wait_until(|s| s.contains("never"))
                .unwrap_err()
                .to_string()
        });
        assert!(msg.contains(shape), "{label} not named in: {msg}");
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn replies_are_not_echoed_into_the_screen() -> termlens::Result<()> {
    // The reply travels the input path; unless the app prints it, it must
    // never appear in the grid. Raw mode keeps the line discipline from
    // echoing what the "terminal" typed back, and `--skip` reads the reply
    // without printing it.
    let mut t = probe(&[
        "--raw-mode",
        "before",
        "--csi",
        "5n",
        "--skip",
        "4",
        " after",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("before after"))?;
    assert!(
        !t.screen().text().contains("[0n"),
        "reply leaked into the grid:\n{}",
        t.screen()
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_probe_then_enable_application_gets_its_mouse() -> termlens::Result<()> {
    // The loop this closes on itself: the application probes `?1000$p`, is
    // told "not recognized", concludes the terminal has no mouse and never
    // sends `CSI ?1000h` — and `click` then refuses, blaming the
    // application for a decision termlens caused.
    //
    // The program prints the reply it got before it enables tracking, and
    // the wait below asserts the reply *and* the marker together: a
    // regression to "unrecognized" shows up as `;0$y` on the grid and the
    // wait fails, rather than passing quietly. `CLICK:` is the last thing
    // painted before the read, and it follows the enable in the stream, so
    // both `?1000h` and the SGR `?1006h` have been seen once it shows
    // (#502) — `?1000h` alone would already satisfy `mouse_mode()`.
    let mut t = probe(&[
        "--raw-mode",
        "--csi",
        "?1000$p",
        "MOUSE-ON:",
        "--read",
        "11",
        "|",
        "--raw",
        r"\e[?1000h\e[?1006h",
        "CLICK:",
        "--read",
        "20",
        "--wait",
    ])?;
    // `;2$y` = implemented and currently reset. The application proceeds —
    // and the wait covers the enable that follows the marker, since the
    // click below is refused until the terminal has seen `CSI ?1000 h`.
    t.wait_until(|s| {
        s.contains("MOUSE-ON:E[?1000;2$y|CLICK:") && s.mouse_mode() != termlens::MouseMode::None
    })?;

    t.click(9, 4)?;
    // Press and release, SGR-encoded, 1-based on the wire.
    t.wait_until(|s| s.contains("CLICK:E[<0;10;5ME[<0;10;5m"))?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Each mouse tracking mode is answered on its own evidence now that the
/// tracker keeps the set the application asked for (#151). Before, a probe
/// for a member other than the last one enabled — which is every probe
/// after crossterm's three-at-once enable — was answered "not recognized".
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn decrqm_answers_each_mouse_tracking_mode_on_its_own() -> termlens::Result<()> {
    // Reply values: 1 = set, 2 = reset, 0 = not recognized. The reply is
    // `ESC [ ? <mode> ; <value> $ y`, so its length follows the mode's.
    for (sequence, reply_len, expect, label) in [
        (
            r"\e[?1000h\e[?1002h\e[?1003h\e[?1002$p",
            "11",
            "[?1002;1$y",
            "a member other than the last enabled is set",
        ),
        (
            r"\e[?1000h\e[?1002h\e[?1003h\e[?9$p",
            "8",
            "[?9;2$y",
            "a member never asked for is reset, not unrecognized",
        ),
        (
            r"\e[?1000h\e[?1002h\e[?1003h\e[?1003l\e[?1003$p",
            "11",
            "[?1003;2$y",
            "a released member is reset while the others stay",
        ),
        (
            r"\e[?1000h\e[?1002h\e[?1003h\e[?1003l\e[?1002$p",
            "11",
            "[?1002;2$y",
            "and the others with it, as xterm's one tracking mode is off (#832)",
        ),
        (
            r"\e[?1003h\e[?1000l\e[?1003$p",
            "11",
            "[?1003;2$y",
            "a reset of another member ends the one in force (#832)",
        ),
        (
            r"\e[?1003h\e[?1000l\e[?1002h\e[?1003$p",
            "11",
            "[?1003;2$y",
            "and a set after it does not bring it back (#832)",
        ),
    ] {
        let mut t = common::spawn_emit(
            Terminal::builder()
                .size(80, 6)
                .timeout(Duration::from_secs(10)),
            &[
                "--raw-mode",
                "--raw",
                sequence,
                "--read",
                reply_len,
                " DONE",
                "--wait",
            ],
        )?;
        t.wait_until(|s| s.contains("DONE"))?;
        let row = t.screen().row_text(0);
        assert!(row.contains(expect), "{label}: got {row:?}");
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    Ok(())
}

/// Mode 1004 is now answerable, because termlens tracks it exactly — the
/// honesty rule's precondition. Before, an application probing for focus
/// support was told "not recognized" even right after enabling it.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn decrqm_answers_for_focus_reporting() -> termlens::Result<()> {
    // Reply values: 1 = set, 2 = reset, 0 = not recognized.
    for (sequence, expect, label) in [
        (r"\e[?1004$p", ";2$y", "reset before the app enables it"),
        (r"\e[?1004h\e[?1004$p", ";1$y", "set after enabling"),
        (
            r"\e[?1004h\e[?1004l\e[?1004$p",
            ";2$y",
            "reset again after disabling",
        ),
    ] {
        let mut t = common::spawn_emit(
            Terminal::builder()
                .size(80, 6)
                .timeout(Duration::from_secs(10)),
            &[
                "--raw-mode",
                "--raw",
                sequence,
                "--read",
                "11",
                " DONE",
                "--wait",
            ],
        )?;
        t.wait_until(|s| s.contains("DONE"))?;
        let row = t.screen().row_text(0);
        assert!(row.contains(expect), "{label}: got {row:?}");
        assert!(
            !row.contains(";0$y"),
            "{label}: must not report unrecognized"
        );
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    Ok(())
}

/// Pixel geometry: unset it stays unanswered and named, set it makes the
/// two escape replies and `TIOCGWINSZ` agree instead of contradicting.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn cell_size_answers_the_pixel_reports_and_the_ioctl() -> termlens::Result<()> {
    // Unset: no reply, and the query is named in the next timeout.
    let mut mute = common::spawn_emit(
        Terminal::builder()
            .size(80, 6)
            .timeout(Duration::from_secs(30)),
        &["--csi", "16t", "MARK", "--wait"],
    )?;
    mute.wait_until(|s| s.contains("MARK"))?;
    let err = mute
        .wait_until_for(|s| s.contains("NEVER"), Duration::from_millis(700))
        .expect_err("must time out");
    assert!(err.to_string().contains("^[[16t"), "named: {err}");
    mute.send(Key::Enter)?;

    // Declared: both reports answer from it. `--read-quiet` returns on a
    // 2s timer instead of blocking on a byte count guessed wrong.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(80, 24)
            .cell_size(10, 20)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--csi",
            "16t",
            "cell[",
            "--read-quiet",
            "32",
            "] win[",
            "--csi",
            "14t",
            "--read-quiet",
            "32",
            "] DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let row = t.screen().row_text(0);
    // CSI 6 ; height ; width t   and   CSI 4 ; rows*h ; cols*w t
    assert!(row.contains("cell[E[6;20;10t]"), "{row:?}");
    assert!(row.contains("win[E[4;480;800t]"), "{row:?}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The ioctl must agree with the escape replies, and a resize must move
/// both — otherwise an application gets two different answers to the same
/// question depending on how it asks.
#[test]
#[cfg_attr(windows, ignore = "TIOCGWINSZ is a Unix ioctl")]
fn tiocgwinsz_agrees_with_the_declared_cell_size() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(80, 24)
            .cell_size(10, 20)
            .timeout(Duration::from_secs(20)),
        &[
            "--winsize",
            "NL",
            "--wait",
            "--winsize",
            "NL",
            "DONE",
            "--wait",
        ],
    )?;
    // The whole report, not `px`: that fires partway through the 16-byte
    // line (#502).
    t.wait_until(|s| s.contains("80x24 px 800x480"))?;

    t.resize(40, 12)?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert!(
        t.screen().contains("40x12 px 400x240"),
        "a resize must recompute it:\n{}",
        t.screen()
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Declaring graphics support is how an application that probes first can
/// reach its pixel path at all. The default claims nothing, which is what
/// makes the declaration meaningful.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn declared_graphics_support_reaches_the_probe() -> termlens::Result<()> {
    // Default: DA1 has no `4`, and the kitty probe goes unanswered.
    let mut plain = common::spawn_emit(
        Terminal::builder()
            .size(80, 6)
            .timeout(Duration::from_secs(10)),
        &["--raw-mode", "--csi", "c", "--read", "9", " DONE", "--wait"],
    )?;
    plain.wait_until(|s| s.contains("DONE"))?;
    let row = plain.screen().row_text(0);
    assert!(
        row.contains("[?62;22c"),
        "nothing claimed by default: {row:?}"
    );
    assert!(!row.contains(";4;"), "no sixel by default: {row:?}");
    plain.send(Key::Enter)?;

    // Sixel declared: DA1 gains `4`, so a probing application sees it.
    let mut sixel = common::spawn_emit(
        Terminal::builder()
            .size(80, 6)
            .graphics(termlens::Graphics::Sixel)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--csi",
            "c",
            "--read",
            "11",
            " DONE",
            "--wait",
        ],
    )?;
    sixel.wait_until(|s| s.contains("DONE"))?;
    assert!(
        sixel.screen().row_text(0).contains("[?62;4;22c"),
        "{:?}",
        sixel.screen().row_text(0)
    );
    sixel.send(Key::Enter)?;

    // Kitty declared: the a=q probe, as kitty's protocol gives it, is
    // answered OK, echoing the id.
    let mut kitty = common::spawn_emit(
        Terminal::builder()
            .size(80, 6)
            .graphics(termlens::Graphics::Kitty)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e_Gi=7,s=1,v=1,a=q,t=d,f=24;AAAA\e\\",
            "--read",
            "9",
            " DONE",
            "--wait",
        ],
    )?;
    kitty.wait_until(|s| s.contains("DONE"))?;
    assert!(
        kitty.screen().row_text(0).contains("_Gi=7;OK"),
        "the reply echoes the id the probe named: {:?}",
        kitty.screen().row_text(0)
    );
    kitty.send(Key::Enter)?;
    Ok(())
}

/// XTGETTCAP was the last of the common startup probes with no reply. Both
/// halves matter: a known capability is answered truthfully, and an unknown
/// one is *explicitly* declined — which is what turns a hang into a decision.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_answers_what_it_knows_and_declines_the_rest() -> termlens::Result<()> {
    // TN=544e, colors=636f6c6f7273, and a made-up name that must be refused.
    // Wide enough that the three replies stay on one row.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(200, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\eP+q544e;636f6c6f7273;7a7a7a7a\e\\",
            "--read-quiet",
            "200",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let text = t.screen().text();

    // TN -> "xterm-256color", hex 787465726d2d323536636f6c6f72
    assert!(
        text.contains("P1+r544e=787465726d2d323536636f6c6f72"),
        "TN must report the TERM the child was given:\n{text}"
    );
    // colors -> "256", hex 323536
    assert!(
        text.contains("P1+r636f6c6f7273=323536"),
        "colors must be answered:\n{text}"
    );
    // An unknown capability is declined with status 0, not ignored.
    assert!(
        text.contains("P0+r7a7a7a7a"),
        "an unknown capability must be explicitly refused:\n{text}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A request for many capabilities is answered name by name, however long
/// it is: the names came out of the first 128 bytes, so the ones after them
/// got no reply, `kf17` was answered as `kf`, which nobody had asked for,
/// and the timeout said nothing of it (#932).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_answers_every_name_of_a_long_request() -> termlens::Result<()> {
    let names: Vec<String> = std::iter::once("Co".to_owned())
        .chain((1..=20).map(|n| format!("kf{n}")))
        .map(|name| name.bytes().map(|b| format!("{b:02x}")).collect())
        .collect();
    assert_eq!(names.len(), 21);
    // One reply a name: `Co` is 256, and no function key is known.
    let replies: String = names
        .iter()
        .map(|name| match name.as_str() {
            "436f" => format!(r"EP1+r{name}=323536E\"),
            _ => format!(r"EP0+r{name}E\"),
        })
        .collect();
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(400, 3)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            &format!(r"\eP+q{}\e\\", names.join(";")),
            "--read-quiet",
            &replies.len().to_string(),
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(t.screen().row_text(0).trim_end(), format!("{replies} DONE"));

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The names of an XTGETTCAP request are kept up to a bound. Past it the
/// whole ones are answered, and a program that waits for the rest is told
/// about by the timeout, which names the request as cut (#932).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn a_cut_xtgettcap_request_is_named_in_the_timeout() {
    // `Co` and one name of 5,000 digits. The reply to `Co` is 18 bytes, and
    // the program waits for one more.
    let request = format!(r"\eP+q436f;{}\e\\", "6b".repeat(2500));
    let mut t = alive_then_blocked(
        Terminal::builder()
            .size(80, 6)
            .timeout(Duration::from_millis(500)),
        &["--raw-mode", "--raw", &request, "--read-hex", "19"],
    );
    let msg = expire_until_named(&["^[P+q436f;", "4096 bytes"], || {
        t.wait_until(|s| s.contains("never"))
            .unwrap_err()
            .to_string()
    });
    assert!(
        msg.contains("(^[P+q436f;6b6b6b6b6b6b6b6… (the names past 4096 bytes))"),
        "the cut request is not named in: {msg}"
    );
    assert!(msg.contains("this is the cause"), "no diagnosis in: {msg}");
    // Drop kills the blocked child.
}

/// `TN` reports whatever `TERM` the child was actually given, so an
/// application cannot get two different answers to "which terminal is this?".
/// Set twice, the later value is the one the child gets, and so the one `TN`
/// reports: it used to report the first.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_tn_follows_the_configured_term() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(120, 6)
            .env("TERM", "vt100")
            .env("TERM", "xterm")
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\eP+q544e\e\\",
            "--read-quiet",
            "80",
            " term=",
            "--env",
            "TERM",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let text = t.screen().text();
    // "xterm" is hex 787465726d
    assert!(text.contains("P1+r544e=787465726d"), "{text}");
    assert!(text.contains("term=xterm"), "{text}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A key capability must be the bytes termlens actually sends, or an
/// application that reads it and then matches input against it will not
/// match what arrives.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_key_capabilities_match_what_send_emits() -> termlens::Result<()> {
    // kcuu1 = 6b63757531; the value must be ESC [ A = 1b5b41.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(120, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\eP+q6b63757531\e\\",
            "--read-quiet",
            "80",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    let text = t.screen().text();
    assert!(text.contains("P1+r6b63757531=1b5b41"), "{text}");
    // And that is exactly what Key::Up encodes to in default mode.
    assert_eq!(termlens::Key::Up.encode(), b"\x1b[A");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The key capabilities are what the key sends *now*: after DECCKM
/// (`CSI ? 1 h`, which ncurses sends through `smkx` when a program calls
/// `keypad()`), the cursor keys and Home and End send SS3 forms, and
/// XTGETTCAP answers them, as xterm does by running the capability's keysym
/// through its own key input (#831).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_key_answers_follow_cursor_key_mode() -> termlens::Result<()> {
    // kcuu1, khome, kend; each reply is 4 + 10 + 1 + 6 + 2 = about 30 bytes.
    let ask = |deckcm: &str| {
        common::spawn_emit(
            Terminal::builder()
                .size(200, 6)
                .timeout(Duration::from_secs(10)),
            &[
                "--raw-mode",
                "--raw",
                &format!(r"{deckcm}\eP+q6b63757531;6b686f6d65;6b656e64\e\\"),
                "--read-quiet",
                "200",
                " DONE",
                "--read",
                "3",
                " END",
                "--wait",
            ],
        )
    };
    let mut t = ask(r"\e[?1h")?;
    t.wait_until(|s| s.contains("DONE"))?;
    let text = t.screen().text();
    for reply in [
        "P1+r6b63757531=1b4f41",
        "P1+r6b686f6d65=1b4f48",
        "P1+r6b656e64=1b4f46",
    ] {
        assert!(text.contains(reply), "{reply} in {text}");
    }
    // And `send` writes those bytes in this mode (`--read` shows ESC as E).
    t.send(Key::Up)?;
    t.wait_until(|s| s.contains("DONEEOA END"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // Without DECCKM, the normal-mode bytes, as before.
    let mut t = ask("")?;
    t.wait_until(|s| s.contains("DONE"))?;
    let text = t.screen().text();
    for reply in [
        "P1+r6b63757531=1b5b41",
        "P1+r6b686f6d65=1b5b48",
        "P1+r6b656e64=1b5b46",
    ] {
        assert!(text.contains(reply), "{reply} in {text}");
    }
    t.send(Key::Up)?;
    t.wait_until(|s| s.contains("DONEE[A END"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Each key capability is answered by its termcap name as well, as `Co`
/// and `TN` are: ctlseqs.txt names "termcap or terminfo capability names",
/// and Vim asks by the termcap names (`ku`, `kd`, `kr`, `kl`, …) (#831).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY answers or eats the child's queries itself, so they never reach the responder (#149)"
)]
fn xtgettcap_answers_the_termcap_names_of_keys() -> termlens::Result<()> {
    // termcap name, then the bytes `Key::encode` gives that key.
    let keys: [(&str, Key); 10] = [
        ("kb", Key::Backspace),
        ("ku", Key::Up),
        ("kd", Key::Down),
        ("kr", Key::Right),
        ("kl", Key::Left),
        ("kh", Key::Home),
        ("@7", Key::End),
        ("kD", Key::Delete),
        ("kP", Key::PageUp),
        ("kN", Key::PageDown),
    ];
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let request: Vec<String> = keys.iter().map(|(name, _)| hex(name.as_bytes())).collect();
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(200, 10)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            &format!(r"\eP+q{}\e\\", request.join(";")),
            "--read-quiet",
            "400",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("DONE"))?;
    // The replies wrap across rows; join them back.
    let text: String = t.screen().text().replace('\n', "");
    for (name, key) in keys {
        let reply = format!("P1+r{}={}", hex(name.as_bytes()), hex(&key.encode()));
        assert!(text.contains(&reply), "{name}: {reply} in {text}");
    }
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
