//! Where Windows looks for the console of a terminal.
//!
//! When a process opens its first terminal, portable-pty asks for
//! `conpty.dll` by name, and takes the console that ships with Windows if
//! there is none. For a name alone Windows looks in the folder of the running
//! program, in its own folders, in the current folder and in those on PATH.
//! termlens documents PATH as the way to another console. The current folder
//! of a test, or of `termlens inspect`, is wherever somebody happens to be,
//! and no part of the terminal comes from there.
//!
//! `SetDllDirectoryW` with an empty name takes the current folder out. The
//! setting belongs to the whole process, and a program that is started takes
//! it over. So it is made for as long as the first terminal takes to open, and
//! taken back before the program is started, which finds its own libraries as
//! it does without termlens.
//!
//! Two things are left as they are. A program that another thread starts by
//! itself in this moment takes the setting over. And a process that has set
//! the empty name for itself cannot be told from one that has set nothing, so
//! it has the current folder back afterwards.

use std::ptr;
use std::sync::{Mutex, PoisonError};

#[link(name = "kernel32")]
extern "system" {
    fn GetDllDirectoryW(length: u32, buffer: *mut u16) -> u32;
    fn SetDllDirectoryW(folder: *const u16) -> i32;
}

/// Run `open`, which opens a terminal: without the current folder in the
/// search for libraries until one has been opened, and as it is from then on,
/// when nothing is looked for any more.
///
/// A second thread that opens a terminal meanwhile waits for the first.
pub(crate) fn open_terminal<T, E>(open: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    static OPENED: Mutex<bool> = Mutex::new(false);
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if *opened {
        drop(opened);
        return open();
    }
    let _without = WithoutCurrentFolder::new();
    let terminal = open();
    *opened = terminal.is_ok();
    terminal
}

/// While this lives, Windows does not look for libraries in the current folder.
struct WithoutCurrentFolder {
    /// Whether it did before.
    searched: bool,
}

impl WithoutCurrentFolder {
    fn new() -> Self {
        // A process can name a folder that is searched in place of the current
        // one. Then there is nothing to take out, and that folder stays in.
        let searched = !names_a_folder();
        if searched {
            search_current_folder(false);
        }
        Self { searched }
    }
}

impl Drop for WithoutCurrentFolder {
    fn drop(&mut self) {
        if self.searched {
            search_current_folder(true);
        }
    }
}

/// Whether this process has named a folder that is searched in place of the
/// current one.
fn names_a_folder() -> bool {
    let mut room = [0u16; 1];
    // SAFETY: there is room for one character, and Windows writes no more: the
    // zero that ends an empty name. Of a longer one it says the length.
    #[allow(unsafe_code)]
    let length = unsafe { GetDllDirectoryW(1, room.as_mut_ptr()) };
    length > 0
}

/// Put the current folder into the search for libraries, or take it out.
fn search_current_folder(searched: bool) {
    static NO_NAME: [u16; 1] = [0];
    let name = if searched {
        ptr::null()
    } else {
        NO_NAME.as_ptr()
    };
    // SAFETY: null, or an empty name with the zero at its end.
    #[allow(unsafe_code)]
    unsafe {
        SetDllDirectoryW(name);
    }
}
