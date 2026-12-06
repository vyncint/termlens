//! The largest grid termlens accepts, painted whole and waited through
//! (#854).
//!
//! A file of its own, so that no other test of this binary competes with it
//! for the CPU: the claim is about what one wait costs, and the stress
//! workflow runs every binary's tests in parallel. Unix only: the paint is
//! a `sh` and `awk` program.
#![cfg(unix)]

use std::time::{Duration, Instant};

/// A program painting every cell of an `n` x `n` grid, about n² bytes,
/// a character at a time, then `END` over the top-left corner, then running
/// `tail`.
fn paint(n: u16, tail: &str) -> String {
    format!(
        r#"stty -echo; awk 'BEGIN {{ for (r = 1; r <= {n}; r++) {{ printf "\033[%d;1H", r; for (c = 0; c < {n}; c++) printf "%c", 97 + (r + c) % 26 }} printf "\033[1;1HEND" }}'; {tail}"#
    )
}

/// One paint of every cell of a 1000x1000 grid, about 1 MB, waited through
/// by the first `wait_until` on `END`. Each evaluation of the predicate
/// snapshots the grid under the state lock the reader needs for every
/// read, about 90 ms in release, and the wait evaluated after every read:
/// the reader got one read in per snapshot. On the machine #854 was
/// measured on, the paint arrives in 0.95 s with no wait pending, and the
/// wait took 13.4 s, fourteen times that and past the default 5 s timeout.
/// Evaluations are now spaced by their own cost, which keeps the reader at
/// least half the lock's time, and the wait takes 1.7 s there, under twice
/// the paint.
///
/// So the claim is relative. How long the paint takes to arrive is the
/// machine's: `awk` writes it a character or two at a time, half a million
/// writes through the PTY, and the CI runners this suite runs on wait
/// through it in two to three times what that machine takes, up to the
/// 5 s timeout itself. The wait is held to a multiple of the paint
/// measured here, in the same process. Both waits get a minute, so a slow
/// machine fails on the ratio, with both numbers, and not on a timeout. A
/// timer or a scheduler can stall one attempt on a loaded machine, so the
/// wait has three, and one must keep to the bound; without the spacing
/// none comes near it.
///
/// A release-build test: a debug snapshot of this grid takes 600 ms.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a timing claim about release builds; run with --release"
)]
fn a_wait_through_the_largest_paint_costs_a_multiple_of_the_paint() -> termlens::Result<()> {
    let n = 1000;
    let patience = Duration::from_secs(60);
    // The paint with no wait pending, from the spawn until the exit has
    // drained. It goes first, so that whatever a first `sh` and `awk` cost
    // the machine falls on it, which only loosens the bound.
    let mut t = termlens::Terminal::builder()
        .size(n, n)
        .timeout(patience)
        .args(["-c", paint(n, "exit 0").as_str()])
        .spawn("sh")?;
    let start = Instant::now();
    t.wait_exit()?;
    let alone = start.elapsed();
    assert!(t.screen().contains("END"), "{}", t.screen().row_text(0));

    // Twice the paint is what the spacing allows, and a final evaluation;
    // three times and a second leave room for a noisy machine.
    let bound = alone * 3 + Duration::from_secs(1);
    let mut attempts = Vec::new();
    for _ in 0..3 {
        let mut t = termlens::Terminal::builder()
            .size(n, n)
            .timeout(patience)
            .args(["-c", paint(n, "read done").as_str()])
            .spawn("sh")?;
        let start = Instant::now();
        t.wait_until(|s| s.contains("END"))?;
        let waited = start.elapsed();
        // Every row painted, the last one too: row 1000 starts at
        // `97 + 1000 % 26`, an `m`.
        assert!(t.screen().row_text(n - 1).starts_with("mnopqrstuv"));
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
        attempts.push(waited);
        if waited < bound {
            return Ok(());
        }
    }
    panic!(
        "the paint arrives in {alone:.2?} with no wait pending, and every wait \
         through it took longer than {bound:.2?}: {attempts:.2?}"
    );
}
