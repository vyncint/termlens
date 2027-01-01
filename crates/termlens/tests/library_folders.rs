//! On Windows, where a library is looked for while the first terminal is
//! opened (`src/library_folders.rs`): not in the current folder. And in it
//! again afterwards, since a program that is started takes the setting over.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

mod common;
#[path = "../src/library_folders.rs"]
mod library_folders;

/// The library this test looks for: one of Windows' own, under another name.
const LIBRARY: &str = "termlens-test-library.dll";

/// PATH in the process that looks for it. One of its entries is the current
/// folder, two are empty, one stands in quotes, and the last quote is one too many.
const PATH: &str = r#"C:\Windows;;.;"C:\Program Files;x";C:\Windows\System32;;C:\a";."#;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
    fn FreeLibrary(library: *mut std::ffi::c_void) -> i32;
    fn SetDllDirectoryW(folder: *const u16) -> i32;
}

/// Whether Windows finds a library by its name alone.
fn found(name: &str) -> bool {
    let name: Vec<u16> = Path::new(name)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: a name with a zero at its end, and a library that is let go of
    // once, as it was taken once.
    #[allow(unsafe_code)]
    unsafe {
        let library = LoadLibraryW(name.as_ptr());
        if library.is_null() {
            return false;
        }
        FreeLibrary(library);
        true
    }
}

/// Whether this process is one that a test has started for itself: in a folder
/// with [`LIBRARY`] in it, because the current folder belongs to a process. In
/// the test's own process this starts that one, and looks that it succeeds.
fn in_the_folder(test: &str) -> bool {
    const IN_THE_FOLDER: &str = "TERMLENS_TEST_IN_THE_FOLDER";
    if std::env::var_os(IN_THE_FOLDER).is_some() {
        return true;
    }
    let folder = std::env::temp_dir().join(format!("termlens-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let system = std::env::var_os("SystemRoot").expect("Windows has a folder");
    let original = Path::new(&system).join("System32").join("version.dll");
    std::fs::copy(original, folder.join(LIBRARY)).unwrap();
    let out = common::rerun_self(&[])
        .unwrap()
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(IN_THE_FOLDER, "1")
        .env("PATH", PATH)
        .current_dir(&folder)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

#[test]
fn the_current_folder_is_left_out_until_the_first_terminal_is_open() {
    if !in_the_folder("the_current_folder_is_left_out_until_the_first_terminal_is_open") {
        return;
    }
    assert!(
        found(LIBRARY),
        "Windows looks in the current folder by itself"
    );
    // One that fails is tried again in the same way.
    let mut another = None;
    let failed = library_folders::open_terminal(|| {
        assert!(!found(LIBRARY), "not while the first one is opened");
        assert_eq!(
            std::env::var("PATH").as_deref(),
            Ok(r#"C:\Windows;"C:\Program Files;x";C:\Windows\System32;C:\a""#)
        );
        // A second thread is about to start a program, which gets the whole PATH.
        another = Some(std::thread::spawn(|| {
            let is_path = |name: &std::ffi::OsStr| name.eq_ignore_ascii_case("PATH");
            library_folders::variables().find(|(name, _)| is_path(name))
        }));
        std::thread::sleep(std::time::Duration::from_millis(50));
        Err::<(), _>("no terminal")
    });
    assert_eq!(failed, Err("no terminal"));
    let (_, path) = another.unwrap().join().unwrap().expect("PATH is set");
    assert_eq!(path, PATH, "for a program that another thread starts");
    assert!(found(LIBRARY), "the setting was taken back after a failure");
    assert_eq!(std::env::var("PATH").as_deref(), Ok(PATH), "and PATH too");
    library_folders::open_terminal(|| {
        assert!(!found(LIBRARY), "not at the second try");
        // As another thread could do it in this moment.
        std::env::set_var("PATH", r"C:\Windows");
        Ok::<_, &str>(())
    })
    .unwrap();
    assert!(found(LIBRARY), "a program started now looks there as usual");
    let path = std::env::var("PATH");
    assert_eq!(path.as_deref(), Ok(r"C:\Windows"), "nobody takes it back");
    // Nothing is looked for any more, so nothing is changed.
    library_folders::open_terminal(|| {
        assert!(found(LIBRARY), "left alone once a terminal was open");
        Ok::<_, &str>(())
    })
    .unwrap();
}

/// A process can name a folder of its own, which takes the place of the
/// current one. Its libraries are found there all the time.
#[test]
fn a_folder_that_the_process_has_named_stays_in_the_search() {
    if !in_the_folder("a_folder_that_the_process_has_named_stays_in_the_search") {
        return;
    }
    let named = std::env::current_dir().unwrap();
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    assert!(!found(LIBRARY), "nothing leads there yet");
    let name: Vec<u16> = named.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a name with a zero at its end. Windows copies it.
    #[allow(unsafe_code)]
    let done = unsafe { SetDllDirectoryW(name.as_ptr()) };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
    library_folders::open_terminal(|| {
        assert!(found(LIBRARY), "while the first terminal is opened");
        Ok::<_, &str>(())
    })
    .unwrap();
    assert!(found(LIBRARY), "and afterwards");
}
