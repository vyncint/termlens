use termlens::Key;

#[test]
fn down_selects_the_next_task_and_q_quits() -> termlens::Result<()> {
    // Starts `myapp` of this package at 80x24, with an empty environment and
    // 5 seconds for every wait.
    let mut t = termlens::bin!("myapp")?;

    // Wait for the text the program draws last, then until the picture stands
    // still, and compare it with the saved one, colours included.
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("q quit"));

    // After a key, wait for what the key CHANGES, and look at the screen that
    // the wait returns.
    t.send(Key::Down)?;
    let screen = t.wait_until(|s| s.contains("> Call Ada"))?;
    assert!(!screen.contains("> Buy milk"), "both selected:\n{screen}");

    // Quit, and check that the terminal was given back.
    t.send(Key::Char('q'))?;
    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");
    let screen = t.screen();
    assert!(!screen.alternate_screen() && screen.cursor_visible());
    Ok(())
}
