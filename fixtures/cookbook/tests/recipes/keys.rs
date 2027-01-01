use termlens::Key;

#[test]
fn down_selects_the_next_task_and_d_marks_it_done() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| s.contains("> Buy milk"))?;

    t.send(Key::Down)?;
    // The wait returns the screen it accepted: look at that one.
    let screen = t.wait_until(|s| s.contains("> Call Ada"))?;
    assert!(!screen.contains("> Buy milk"), "both selected:\n{screen}");

    t.send(Key::Char('d'))?;
    t.wait_until(|s| s.contains("Call Ada (done)") && s.contains("2 open"))?;
    Ok(())
}
