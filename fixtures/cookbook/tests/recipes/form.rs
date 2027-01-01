use termlens::Key;

#[test]
fn a_new_task_can_be_corrected_while_typing() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| s.contains("q quit"))?;

    t.send(Key::Char('a'))?;
    t.wait_until(|s| s.contains("New task:"))?;
    t.send_str("Feed the cats")?;
    t.send(Key::Backspace)?;
    t.send(Key::Enter)?;

    let screen = t.wait_until(|s| s.contains("> Feed the cat"))?;
    assert!(!screen.contains("cats"), "Backspace did nothing:\n{screen}");
    assert!(screen.contains("4 open"), "not counted:\n{screen}");
    Ok(())
}
