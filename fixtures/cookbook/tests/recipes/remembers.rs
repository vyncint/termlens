use std::path::Path;

use termlens::{Key, Terminal};

/// Starts `myapp hello` with `home` as its home folder.
fn hello(home: &Path) -> termlens::Result<Terminal> {
    termlens::bin!(
        "myapp",
        args(["hello"]),
        env("HOME", home),
        env("USERPROFILE", home) // what Windows calls it
    )
}

#[test]
fn it_asks_for_the_name_only_once() -> termlens::Result<()> {
    // Empty at first, and deleted at the end: `cargo add --dev tempfile`.
    let home = tempfile::tempdir()?;

    let mut t = hello(home.path())?;
    t.wait_until(|s| s.contains("Who are you?"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Hello, Ada!"))?;
    assert!(t.wait_exit()?.success());

    let mut t = hello(home.path())?;
    t.wait_until(|s| s.contains("Welcome back, Ada!"))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
