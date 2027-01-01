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
//! `SetDllDirectoryW` with an empty name takes the current folder out. And on PATH
//! only whole paths count: of an empty entry, as in `C:\a;;C:\b`, Microsoft does not
//! say what it means. Both settings belong to the whole process, and a program that
//! is started takes them over. So they are made for as long as the first terminal
//! takes to open, and taken back before the program is started, which finds its own
//! libraries as it does without termlens.
//!
//! Two things are left as they are. What another thread does by itself in this
//! moment has the settings too: a library that it loads by name, and a program that
//! it starts. And a process that has set the empty name for itself cannot be told
//! from one that has set nothing, so it has the current folder back afterwards.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[link(name = "kernel32")]
extern "system" {
    fn GetDllDirectoryW(length: u32, buffer: *mut u16) -> u32;
    fn SetDllDirectoryW(folder: *const u16) -> i32;
}

/// Whether this process has opened a terminal. Locked while the first one opens.
fn opened() -> MutexGuard<'static, bool> {
    static OPENED: Mutex<bool> = Mutex::new(false);
    OPENED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The variables of this process, with the whole of PATH.
pub(crate) fn variables() -> std::env::VarsOs {
    let _whole = opened();
    std::env::vars_os()
}

/// Run `open`, which opens a terminal: without the current folder in the
/// search for libraries until one has been opened, and as it is from then on,
/// when nothing is looked for any more.
///
/// A second thread that opens a terminal meanwhile waits for the first.
pub(crate) fn open_terminal<T, E>(open: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let mut opened = opened();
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
    /// PATH as it was and as it is now, if something in it was left out.
    path: Option<(OsString, OsString)>,
}

impl WithoutCurrentFolder {
    fn new() -> Self {
        // A process can name a folder that is searched in place of the current
        // one. Then there is nothing to take out, and that folder stays in.
        let searched = !names_a_folder();
        if searched {
            search_current_folder(false);
        }
        let path = std::env::var_os("PATH").and_then(|path| {
            let whole = whole_entries(&path)?;
            std::env::set_var("PATH", &whole);
            Some((path, whole))
        });
        Self { searched, path }
    }
}

impl Drop for WithoutCurrentFolder {
    fn drop(&mut self) {
        if let Some((path, whole)) = &self.path {
            // Another thread may have set it meanwhile, and that stays.
            if std::env::var_os("PATH").as_ref() == Some(whole) {
                std::env::set_var("PATH", path);
            }
        }
        if self.searched {
            search_current_folder(true);
        }
    }
}

/// `path` with those of its entries that are whole paths, or `None` if all are.
///
/// An entry can stand in quotes, and have a `;` in it then. But a quote can be one
/// too many, and not all that read PATH heed them. So what stands between two `;`
/// inside of an entry has to be a whole path too, unless there is a quote in it: no
/// folder has one in its name.
fn whole_entries(path: &OsStr) -> Option<OsString> {
    const BETWEEN: u16 = b';' as u16;
    const QUOTE: u16 = b'"' as u16;
    let is_whole = |entry: &&[u16]| {
        let entry = entry.strip_prefix(&[QUOTE]).unwrap_or(entry);
        Path::new(&OsString::from_wide(entry)).is_absolute()
    };
    let path: Vec<u16> = path.encode_wide().collect();
    let mut quoted = false;
    let entries = path.split(|&c| {
        quoted ^= c == QUOTE;
        c == BETWEEN && !quoted
    });
    let whole: Vec<&[u16]> = entries
        .filter(is_whole)
        .flat_map(|entry| entry.split(|&c| c == BETWEEN))
        .filter(|part| part.contains(&QUOTE) || is_whole(part))
        .collect();
    let whole = whole.join(&BETWEEN);
    (whole != path).then(|| OsString::from_wide(&whole))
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
