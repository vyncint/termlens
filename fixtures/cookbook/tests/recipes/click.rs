use termlens::MouseMode;

#[test]
#[cfg_attr(windows, ignore = "the Windows console passes no clicks on")]
fn a_click_selects_a_task() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    // The program has to ask for the mouse before it can hear a click.
    let screen = t.wait_until(|s| s.contains("> Buy milk") && s.mouse_mode() != MouseMode::None)?;

    let (row, col) = screen.find("Water the plants").expect("the third task");
    t.click(col, row)?; // column first
    t.wait_until(|s| s.contains("> Water the plants"))?;
    Ok(())
}
