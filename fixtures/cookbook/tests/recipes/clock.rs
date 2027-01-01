#[test]
fn everything_but_the_clock_is_compared() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--clock"]), size(50, 8))?;
    let screen = t.wait_until(|s| s.contains("q quit"))?;

    // The clock is in the first row, from column 42 on. Look at it, then hide it.
    let clock = screen.rect_text(42.., ..1);
    assert_eq!(clock.matches(':').count(), 2, "no time of day: {clock:?}");
    termlens::assert_screen_snapshot!(&screen.mask_rect(42.., ..1));
    Ok(())
}
