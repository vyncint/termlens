use termlens::{Key, MouseMode, Screen};

/// What a program has switched on, it has to switch off again.
fn assert_given_back(s: &Screen) {
    assert!(!s.alternate_screen(), "still on the alternate screen:\n{s}");
    assert!(s.cursor_visible(), "the cursor is still hidden:\n{s}");
    assert_eq!(s.mouse_mode(), MouseMode::None, "the mouse is still on");
    assert!(!s.bracketed_paste(), "pastes still come in brackets");
    assert!(s.line_wrap(), "long lines are cut off");
}

#[test]
fn q_and_ctrl_c_give_the_terminal_back() -> termlens::Result<()> {
    for key in [Key::Char('q'), Key::Ctrl('c')] {
        let mut t = termlens::bin!("myapp")?;
        t.wait_until(|s| s.contains("q quit"))?;
        t.send(key)?;
        let status = t.wait_exit()?;
        assert!(status.success(), "{status}");
        assert_given_back(&t.screen());
    }
    Ok(())
}

#[test]
fn a_crash_gives_it_back_too_and_says_why() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--crash"]))?;
    t.wait_until(|s| s.contains("the task file is damaged"))?;
    let status = t.wait_exit()?;
    assert!(!status.success(), "{status}");
    assert_given_back(&t.screen());
    Ok(())
}

#[test]
#[cfg(unix)] // Windows has no `stty`
fn a_line_can_be_typed_again_afterwards() -> termlens::Result<()> {
    // Raw mode is not on the screen. So a shell starts the program, and
    // prints the settings of the terminal once it has ended.
    let mut t = termlens::Terminal::builder()
        .size(100, 30)
        .args(["-c", "\"$0\"; stty -a", env!("CARGO_BIN_EXE_myapp")])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("q quit"))?;
    t.send(Key::Char('q'))?;
    let settings = t.wait_until(|s| s.contains("icanon"))?;
    assert!(!settings.contains("-icanon"), "still raw:\n{settings}");
    Ok(())
}
