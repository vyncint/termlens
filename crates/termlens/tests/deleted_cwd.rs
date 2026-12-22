//! A child runs where the test process runs, also when that directory has
//! been deleted (#935). In a binary of its own, and in one test, because the
//! working directory belongs to the whole process.
#![cfg(unix)]

use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use termlens::{Error, Terminal};

/// A deleted directory has no name, so asking for it by name fails. That
/// error was dropped, no directory was set, and the child ran in its `$HOME`
/// without a word: a program that reads its configuration from the working
/// directory found the developer's own. A child of `std::process::Command`
/// inherits the deleted one, and so does this one.
#[test]
fn a_child_inherits_a_deleted_working_directory() -> termlens::Result<()> {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("deleted-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let inode = std::fs::metadata(&dir)?.ino().to_string();
    std::env::set_current_dir(&dir)?;
    std::fs::remove_dir(&dir)?;

    for named in [false, true] {
        let mut builder = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .args(["-c", "ls -di .; echo done; read _"]);
        if named {
            builder = builder.current_dir(".");
        }
        match builder.spawn("sh") {
            Ok(mut t) => {
                t.wait_until(|s| s.contains("done"))?;
                let shown = t.screen().text();
                assert!(
                    shown.split_whitespace().any(|word| word == inode),
                    "the child is not in inode {inode}, named: {named}:\n{shown}"
                );
            }
            // Where a deleted directory cannot be entered again, which is
            // not known of macOS, that is an error and no other directory.
            Err(Error::Spawn { reason, .. }) if !cfg!(target_os = "linux") => {
                assert!(reason.contains("cannot enter ."), "{reason}");
            }
            Err(other) => panic!("named: {named}: {other}"),
        }
    }

    // Nothing is in a deleted directory, so a program in it is not found.
    match Terminal::builder().spawn("./app") {
        Err(Error::Spawn { .. }) => {}
        other => panic!("there is no ./app: {:?}", other.map(drop)),
    }
    Ok(())
}
