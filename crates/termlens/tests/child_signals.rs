//! A program starts with the system's defaults for its signals, whatever the
//! test process does with its own. A binary of its own, because ignoring a
//! signal is a setting of the whole process.

mod common;

#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use termlens::Terminal;

/// A test started by `nohup`, or by a runner that ignores some signals, hands
/// that on to every program it starts, and so does a test that blocks one. A
/// program then does not end at Ctrl-C, or never runs the handler the test is
/// about. Each signal here is ignored or blocked in the test process, and the
/// program has to get it (#1003: each way of starting one sees to that
/// itself).
///
/// A shell cannot set a trap for a signal that was ignored when it started,
/// and a blocked one never arrives, so a name that is missing on the screen
/// names the signal.
#[cfg(unix)]
#[test]
fn a_program_gets_the_signals_the_test_process_ignores_or_blocks() -> termlens::Result<()> {
    const SCRIPT: &str = "for s in HUP INT QUIT ALRM TERM PIPE USR1 USR2; do \
                          trap \"echo got $s\" $s; kill -$s $$; done; echo end; read _";

    // SAFETY: SIG_IGN installs no handler, and the mask is a value of this
    // function's own, initialised by sigemptyset.
    #[allow(unsafe_code)]
    unsafe {
        for signal in [
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGALRM,
            libc::SIGTERM,
            libc::SIGPIPE,
        ] {
            libc::signal(signal, libc::SIG_IGN);
        }
        let mut blocked = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(blocked.as_mut_ptr());
        for signal in [libc::SIGUSR1, libc::SIGUSR2, libc::SIGINT] {
            libc::sigaddset(blocked.as_mut_ptr(), signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, blocked.as_ptr(), std::ptr::null_mut());
    }
    for program in common::each_way(std::path::Path::new("/bin/sh")) {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(20))
            .args(["-c", SCRIPT])
            .spawn(&program.name)?;
        t.wait_until(|s| s.contains("end"))?;
        let screen = t.screen();
        for name in ["HUP", "INT", "QUIT", "ALRM", "TERM", "PIPE", "USR1", "USR2"] {
            assert!(
                screen.contains(&format!("got {name}")),
                "{}: SIG{name} did not arrive:\n{screen}",
                program.name.display()
            );
        }
    }
    Ok(())
}

/// Windows has one such setting, and Git's bash makes it for all that it starts
/// without a terminal, as in a step of a GitHub workflow with `shell: bash`. So
/// a program did not end at Ctrl+C there, and at a desk it did.
#[cfg(windows)]
#[test]
fn a_program_hears_ctrl_c_though_the_test_process_ignores_it() -> termlens::Result<()> {
    extern "system" {
        fn SetConsoleCtrlHandler(handler: *const std::ffi::c_void, add: i32) -> i32;
    }
    const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;

    // SAFETY: no handler, and a number: this process ignores Ctrl+C from here on.
    #[allow(unsafe_code)]
    let done = unsafe { SetConsoleCtrlHandler(std::ptr::null(), 1) };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
    for _ in 0..2 {
        let mut t = common::emit(&["ready", "--wait"])?;
        t.wait_until(|s| s.contains("ready"))?;
        t.send(termlens::Key::Ctrl('c'))?;
        assert_eq!(t.wait_exit()?.code(), Some(STATUS_CONTROL_C_EXIT));
    }
    Ok(())
}
