use termlens::Key;

#[test]
fn a_narrow_window_still_shows_everything() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", size(50, 8))?; // columns, then rows
    t.wait_until(|s| s.contains("> Buy milk"))?;
    // First a key and its effect: now the program listens for sure.
    t.send(Key::Down)?;
    t.wait_until(|s| s.contains("> Call Ada"))?;

    t.resize(30, 8)?;
    // Only the new layout has no frame.
    termlens::assert_screen_snapshot!(t, after = |s| !s.contains("┌") && s.contains("q quit"));
    Ok(())
}
