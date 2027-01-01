#[test]
fn list_prints_the_tasks() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["list"]), size(40, 6))?;

    // Wait for the last line, then for the end of the program.
    t.wait_until(|s| s.contains("3 tasks"))?;
    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");

    termlens::assert_screen_snapshot!(t);
    Ok(())
}

#[test]
fn an_unknown_command_is_refused() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["lsit"]))?;
    t.wait_until(|s| s.contains("unknown command: lsit"))?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    Ok(())
}
