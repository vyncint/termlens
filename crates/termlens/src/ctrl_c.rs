//! A program hears Ctrl+C on Windows, whatever the test process does.
//!
//! Windows lets a process ignore Ctrl+C, and every process that it starts
//! takes that over. Git's bash makes what it starts without a terminal ignore
//! it, as in a step of a GitHub workflow with `shell: bash`: cargo, the test,
//! and so the program in its terminal. `send(Key::Ctrl('c'))` ended a program
//! at a desk, and in such a step the same test ran out of time.
//!
//! On Unix a program starts with the default for SIGINT (`spawn.rs`). This is
//! the same for Windows. The setting is one of the whole process, so it is
//! made for as long as a program takes to start, and taken back afterwards.

use std::ffi::c_void;
use std::mem::offset_of;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCtrlHandler(handler: *const c_void, add: i32) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetCurrentPeb() -> *const Environment;
}

/// The beginning of `PEB`, the process environment block.
#[repr(C)]
struct Environment {
    _flags: [u8; 4],
    _mutant_image_loader: [*const c_void; 3],
    parameters: *const Parameters,
}

/// The beginning of `RTL_USER_PROCESS_PARAMETERS`.
#[repr(C)]
struct Parameters {
    _lengths_and_flags: [u32; 4],
    _console: *const c_void,
    console_flags: AtomicU32,
}

// Where the two fields are, on 64 bits and on 32, as the symbols that Microsoft
// publishes for debuggers have them.
const _: () = {
    let wide = cfg!(target_pointer_width = "64");
    assert!(offset_of!(Environment, parameters) == if wide { 0x20 } else { 0x10 });
    assert!(offset_of!(Parameters, console_flags) == if wide { 0x18 } else { 0x14 });
};

/// The bit of `console_flags` that says that Ctrl+C is ignored.
const IGNORED: u32 = 1;

/// Make this process ignore Ctrl+C, or hear it again.
fn ignore(ignored: bool) {
    // SAFETY: no handler, and a number.
    #[allow(unsafe_code)]
    unsafe {
        SetConsoleCtrlHandler(ptr::null(), i32::from(ignored));
    }
}

/// Whether this process ignores Ctrl+C. No call answers that. So this looks
/// where the one above keeps it, which Microsoft does not document.
fn ignored() -> bool {
    // SAFETY: Windows makes both blocks before a process runs, and they stay
    // where they are until it has ended. Another thread may write the field at
    // any time, so it is read as an atomic.
    #[allow(unsafe_code)]
    let flags = unsafe { &(*(*RtlGetCurrentPeb()).parameters).console_flags };
    flags.load(Ordering::Relaxed) & IGNORED != 0
}

/// The programs that are being started in this process.
struct Starts {
    running: usize,
    /// Whether the process ignores Ctrl+C otherwise.
    ignored_before: bool,
}

fn starts() -> MutexGuard<'static, Starts> {
    static STARTS: Mutex<Starts> = Mutex::new(Starts {
        running: 0,
        ignored_before: false,
    });
    STARTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// While this lives, a program that is started hears Ctrl+C.
pub(crate) struct Heard(());

impl Heard {
    pub(crate) fn by_what_starts_now() -> Self {
        Self::told_by(ignored)
    }

    /// `ignored` is the function above, and in a test one that looks in the
    /// wrong place.
    fn told_by(ignored: fn() -> bool) -> Self {
        let mut starts = starts();
        let before = ignored();
        ignore(false);
        // Believed only if the call has changed it.
        starts.ignored_before |= before && !ignored();
        starts.running += 1;
        Self(())
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        let mut starts = starts();
        starts.running -= 1;
        if starts.running == 0 && std::mem::take(&mut starts.ignored_before) {
            ignore(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The process has its own setting back once the last of several programs
    /// has started. In a process of its own: the other tests of this binary
    /// start programs all the time.
    #[test]
    fn the_process_has_its_setting_back_after_the_last_start() {
        const ALONE: &str = "TERMLENS_TEST_CTRL_C_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let output = std::process::Command::new(std::env::current_exe().expect("this binary"))
                .args(["--exact", "--nocapture"])
                .arg("ctrl_c::tests::the_process_has_its_setting_back_after_the_last_start")
                .env(ALONE, "1")
                .output()
                .expect("this binary runs again");
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && said.contains("1 passed"),
                "{said}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        for ignores in [true, false, true] {
            ignore(ignores);
            assert_eq!(ignored(), ignores, "the setting is read where it is kept");
            let first = Heard::by_what_starts_now();
            assert!(!ignored(), "{ignores}: one program starts");
            let second = Heard::by_what_starts_now();
            drop(first);
            assert!(!ignored(), "{ignores}: the other one still starts");
            drop(second);
            assert_eq!(ignored(), ignores, "both have started");
        }

        ignore(true);
        let panicked = std::panic::catch_unwind(|| {
            let _heard = Heard::by_what_starts_now();
            panic!("a start that panics");
        });
        assert!(panicked.is_err() && ignored(), "a panic changes nothing");

        // A Windows that keeps the setting elsewhere: what is read there says
        // `true` before the call and after it, and is not believed.
        ignore(false);
        drop(Heard::told_by(|| true));
        assert!(!ignored(), "the process hears Ctrl+C as before");
    }
}
