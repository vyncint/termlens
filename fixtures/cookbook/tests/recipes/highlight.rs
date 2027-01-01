use termlens::{Cell, Key};

/// How `myapp` marks the selected row: in swapped colours.
fn marked(cell: &Cell) -> bool {
    cell.style().reverse
}

#[test]
fn the_highlight_is_on_the_selected_row() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| !s.find_all_styled("Buy milk", marked).is_empty())?;

    t.send(Key::Down)?;
    let screen = t.wait_until(|s| !s.find_all_styled("Call Ada", marked).is_empty())?;

    // Nothing else is marked: this finds every stretch in swapped colours.
    let all = screen.runs_where(marked);
    assert_eq!(all.len(), 1, "{all:?}");
    Ok(())
}
