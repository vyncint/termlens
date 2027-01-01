//! A program starts with the system's defaults for its signals, whatever the
//! test process does with its own. A binary of its own, because ignoring a
//! signal is a setting of the whole process.
#![cfg(unix)]

mod common;

use std::time::Duration;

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
