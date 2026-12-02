//! The largest grid termlens accepts, painted whole, waited through within
//! the default timeout (#854).
//!
//! A file of its own, so that no other test of this binary competes with it
//! for the CPU: the claim is about what one wait costs, and the stress
//! workflow runs every binary's tests in parallel.

/// One paint of every cell of a 1000x1000 grid, about 1 MB, then `END` over
/// the top-left corner, and the first `wait_until` on `END` under the
/// builder's default 5 s timeout. Each evaluation of the predicate snapshots
/// the grid under the state lock the reader needs for every read, about
/// 90 ms here in release, and the wait evaluated after every read: the
/// reader got one read of at most 8 KiB in per snapshot, and the wait timed
/// out, `END` showing after 8 to 14 s. Evaluations are now spaced by their
/// own cost.
///
/// A release-build test: a debug snapshot of this grid takes 600 ms, and
/// how long the paint takes to wait through there depends on the machine.
#[test]
#[cfg(unix)]
#[cfg_attr(
    debug_assertions,
    ignore = "a timing claim about release builds; run with --release"
)]
fn a_full_paint_of_the_largest_grid_is_waited_through_in_time() -> termlens::Result<()> {
    let n = 1000;
    let script = format!(
        r#"stty -echo; awk 'BEGIN {{ for (r = 1; r <= {n}; r++) {{ printf "\033[%d;1H", r; for (c = 0; c < {n}; c++) printf "%c", 97 + (r + c) % 26 }} printf "\033[1;1HEND" }}'; read done"#
    );
    let mut t = termlens::Terminal::builder()
        .size(n, n)
        .args(["-c", script.as_str()])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("END"))?;
    // Every row painted, the last one too: row 1000 starts at
    // `97 + 1000 % 26`, an `m`.
    assert!(t.screen().row_text(n - 1).starts_with("mnopqrstuv"));
    t.send(termlens::Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}
