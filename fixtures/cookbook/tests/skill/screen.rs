use termlens::{Color, Key, MouseMode};

#[test]
fn what_a_screen_can_tell() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", size(50, 8))?;
    let first = t.snapshot_after(|s| s.contains("q quit"))?;

    // Places: row first.
    assert_eq!(first.find("Tasks"), Some((0, 0)));
    assert_eq!(first.find("> Buy milk"), Some((2, 1)));
    assert_eq!(first.row_text(3).trim_matches(['│', ' ']), "Call Ada");
    // A part of the screen: columns first.
    assert!(!first.rect_text(.., 1..7).contains("quit"));

    // Colours: the title is bold, in colour 6, and one row is in swapped colours.
    let title = first.cell(0, 0).expect("on the screen").style();
    assert_eq!((title.fg, title.bold), (Color::Indexed(6), true));
    assert_eq!(first.find_by(|cell| cell.style().reverse), Some((2, 1)));
    let marked = first.runs_where(|cell| cell.style().reverse);
    assert_eq!((marked.len(), marked[0].row), (1, 2), "{marked:?}");

    // What the program has switched on.
    assert!(first.alternate_screen() && !first.cursor_visible());
    if cfg!(not(windows)) {
        assert_ne!(first.mouse_mode(), MouseMode::None);
    }

    // What a key has changed: two rows, and nothing else.
    t.send(Key::Down)?;
    let second = t.snapshot_after(|s| s.contains("> Call Ada"))?;
    let changes = first.diff(&second);
    let rows: Vec<u16> = changes.changed_rows().collect();
    assert_eq!(rows, [2, 3], "{changes}");
    Ok(())
}
