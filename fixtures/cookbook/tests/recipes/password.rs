use termlens::Key;

#[test]
fn the_password_stays_hidden() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["login"]))?;
    t.wait_until(|s| s.contains("Password:"))?;
    t.send_str("opensesame")?;
    t.send(Key::Enter)?;

    // The answer shows that the password has arrived.
    let screen = t.wait_until(|s| s.contains("Welcome!"))?;
    let text = screen.full_text(); // also what has scrolled away
    assert!(!text.contains("opensesame"), "it can be read:\n{text}");
    Ok(())
}
