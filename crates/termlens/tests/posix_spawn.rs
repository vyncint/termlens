//! What the C library's own `posix_spawn` gives a program that it starts on a
//! terminal (#1003).
//!
//! termlens starts programs with it on Linux, and not on macOS. The kernel of
//! macOS makes the new session only after it has opened the program's files,
//! and only a program that leads a session gets a controlling terminal by
//! opening one. That was read in the source of the kernel. This is the proof.
//! The day it fails on macOS because the program has one after all,
//! `src/spawn.rs` can do without `fork` there as well.
#![cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]

mod common;

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Each line names one thing that a program in a terminal needs. The shell
/// then waits for a line, so that nothing is lost to an exit before the read.
/// It cannot set a trap for a signal that was ignored when it started, and a
/// blocked one never arrives.
const PROBE: &str = r#"[ "$(pwd -P)" = "$1" ] && echo directory
(: >&"$2") 2>/dev/null || echo no-other-descriptor
[ "$(ps -o pgid= -p $$ | tr -d ' ')" = "$$" ] && echo leads-its-group
(exec 3</dev/tty) 2>/dev/null && echo controlling-terminal
[ "$(ps -o tpgid= -p $$ | tr -d ' ')" = "$$" ] && echo foreground-group
for s in HUP INT QUIT ALRM TERM PIPE USR1 USR2; do trap "echo SIG$s" $s; kill -$s $$; done
echo finished
read _"#;

const SIGNALS: [libc::c_int; 7] = [
    libc::SIGCHLD,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
    libc::SIGPIPE,
];

type Actions = *mut libc::posix_spawn_file_actions_t;

/// A call that this C library may not have yet.
fn find<F: Copy>(name: &CStr) -> F {
    // SAFETY: the name ends in a NUL. Each caller names the type that the C
    // library declares for the function, and a function pointer is as large
    // as the pointer that dlsym returns, which the first assertion checks.
    #[allow(unsafe_code)]
    unsafe {
        assert_eq!(size_of::<F>(), size_of::<*mut libc::c_void>());
        let found = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        assert!(!found.is_null(), "{name:?} is missing");
        std::mem::transmute_copy(&found)
    }
}

/// Start `file` with a session of its own, default signals, in `dir`, with
/// the terminal `tty` and no other descriptor.
fn start(file: &Path, args: &[&str], dir: &Path, tty: &Path) -> io::Result<libc::pid_t> {
    let text = |bytes: &[u8]| CString::new(bytes).expect("no NUL in it");
    let (file, dir, tty) = (
        text(file.as_os_str().as_bytes()),
        text(dir.as_os_str().as_bytes()),
        text(tty.as_os_str().as_bytes()),
    );
    let strings: Vec<CString> = std::iter::once("program")
        .chain(args.iter().copied())
        .map(|arg| text(arg.as_bytes()))
        .collect();
    let mut argv: Vec<*mut libc::c_char> = strings.iter().map(|s| s.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let path = text(format!("PATH={}", std::env::var("PATH").unwrap_or_default()).as_bytes());
    let envp = [path.as_ptr().cast_mut(), std::ptr::null_mut()];

    // The libc crate names neither for macOS: POSIX_SPAWN_SETSID, and
    // POSIX_SPAWN_CLOEXEC_DEFAULT, which closes whatever the actions do not
    // open. Linux has `closefrom` for that.
    #[cfg(target_os = "macos")]
    let flags = 0x0400 | 0x4000;
    #[cfg(not(target_os = "macos"))]
    let flags = i32::from(libc::POSIX_SPAWN_SETSID);
    let flags = flags | libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETSIGMASK;

    let ok = |errno: libc::c_int| match errno {
        0 => Ok(()),
        errno => Err(io::Error::from_raw_os_error(errno)),
    };
    let mut pid = 0;
    // SAFETY: the strings and lists above live longer than the calls, and
    // each ends in a NUL or a null pointer. The actions, the attributes and
    // the sets are initialised before they are used. A test may leave it to
    // the end of the process to give them back.
    #[allow(unsafe_code)]
    unsafe {
        let mut actions = MaybeUninit::uninit();
        let actions: Actions = actions.as_mut_ptr();
        ok(libc::posix_spawn_file_actions_init(actions))?;
        let mut attributes = MaybeUninit::uninit();
        let attributes = attributes.as_mut_ptr();
        ok(libc::posix_spawnattr_init(attributes))?;
        let mut signals = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(signals.as_mut_ptr());
        ok(libc::posix_spawnattr_setsigmask(
            attributes,
            signals.as_ptr(),
        ))?;
        for signal in SIGNALS {
            libc::sigaddset(signals.as_mut_ptr(), signal);
        }
        ok(libc::posix_spawnattr_setsigdefault(
            attributes,
            signals.as_ptr(),
        ))?;
        ok(libc::posix_spawnattr_setflags(attributes, flags as _))?;
        ok(libc::posix_spawn_file_actions_addopen(
            actions,
            0,
            tty.as_ptr(),
            libc::O_RDWR,
            0,
        ))?;
        ok(libc::posix_spawn_file_actions_adddup2(actions, 0, 1))?;
        ok(libc::posix_spawn_file_actions_adddup2(actions, 0, 2))?;
        let chdir: unsafe extern "C" fn(Actions, *const libc::c_char) -> libc::c_int =
            find(c"posix_spawn_file_actions_addchdir_np");
        ok(chdir(actions, dir.as_ptr()))?;
        #[cfg(not(target_os = "macos"))]
        {
            let close_from: unsafe extern "C" fn(Actions, libc::c_int) -> libc::c_int =
                find(c"posix_spawn_file_actions_addclosefrom_np");
            ok(close_from(actions, 3))?;
        }
        ok(libc::posix_spawn(
            &mut pid,
            file.as_ptr(),
            actions,
            attributes,
            argv.as_ptr(),
            envp.as_ptr(),
        ))?;
    }
    Ok(pid)
}

/// Both ends of a new terminal, and the name of the program's end.
fn terminal() -> (File, File, std::path::PathBuf) {
    let (mut master, mut slave, mut name) = (-1, -1, [0u8; 256]);
    // SAFETY: openpty writes two descriptors and a name, which is far shorter
    // than the array, and the two are this function's to own.
    #[allow(unsafe_code)]
    unsafe {
        let opened = libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr().cast(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        assert_eq!(opened, 0, "{}", io::Error::last_os_error());
        let name = CStr::from_bytes_until_nul(&name).expect("a name");
        let name = Path::new(std::ffi::OsStr::from_bytes(name.to_bytes())).to_owned();
        (File::from_raw_fd(master), File::from_raw_fd(slave), name)
    }
}

/// A child, killed and reaped when this goes out of scope.
struct Child(libc::pid_t);

impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: the pid is this process's own child, which nothing else
        // reaps, and waitpid takes a null pointer for a status nobody wants.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(self.0, libc::SIGKILL);
            libc::waitpid(self.0, std::ptr::null_mut(), 0);
        }
    }
}

#[test]
fn posix_spawn_gives_all_but_a_controlling_terminal_on_macos() {
    // What the test process does with its signals must not reach the program.
    // SAFETY: SIG_IGN installs no handler, and the set is initialised by
    // sigemptyset.
    #[allow(unsafe_code)]
    unsafe {
        for signal in SIGNALS {
            if signal != libc::SIGCHLD {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
        let mut blocked = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(blocked.as_mut_ptr());
        libc::sigaddset(blocked.as_mut_ptr(), libc::SIGUSR1);
        libc::sigaddset(blocked.as_mut_ptr(), libc::SIGUSR2);
        libc::pthread_sigmask(libc::SIG_BLOCK, blocked.as_ptr(), std::ptr::null_mut());
    }
    let (mut master, slave, tty) = terminal();
    // openpty leaves both open across an exec, which is what this needs.
    let other = slave.as_raw_fd().to_string();
    assert!(slave.as_raw_fd() > 2);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .canonicalize()
        .expect("the directory is there");
    let args = ["-c", PROBE, "sh", dir.to_str().expect("UTF-8"), &other];
    let child = Child(start(Path::new("/bin/sh"), &args, &dir, &tty).expect("sh starts"));
    drop(slave);

    // SAFETY: getsid takes and returns a number.
    #[allow(unsafe_code)]
    let session = unsafe { libc::getsid(child.0) };
    let (said, heard) = mpsc::channel();
    thread::spawn(move || {
        let (mut seen, mut chunk) = (String::new(), [0; 1024]);
        while !seen.contains("finished") {
            match master.read(&mut chunk) {
                Ok(read) if read > 0 => seen += &String::from_utf8_lossy(&chunk[..read]),
                _ => break,
            }
            let _ = said.send(seen.replace("\r\n", "\n"));
        }
        let _ = master.write_all(b"\n");
        // Not closed before the shell has read it.
        let _ = master.read(&mut chunk);
    });
    let mut seen = String::new();
    while !seen.contains("finished") {
        match heard.recv_timeout(Duration::from_secs(60)) {
            Ok(now) => seen = now,
            Err(stopped) => panic!("{stopped}, and the program had printed:\n{seen}"),
        }
    }

    assert_eq!(session, child.0, "the program leads a session of its own");
    let on_macos = cfg!(target_os = "macos");
    let expected = [
        ("directory", true),
        ("no-other-descriptor", true),
        ("leads-its-group", true),
        ("controlling-terminal", !on_macos),
        ("foreground-group", !on_macos),
        ("SIGHUP", true),
        ("SIGINT", true),
        ("SIGQUIT", true),
        ("SIGALRM", true),
        ("SIGTERM", true),
        ("SIGPIPE", true),
        ("SIGUSR1", true),
        ("SIGUSR2", true),
    ];
    for (what, given) in expected {
        assert_eq!(
            seen.lines().any(|line| line == what),
            given,
            "{what}; the program had printed:\n{seen}"
        );
    }
}

/// Each start that fails does so at once, with the reason of the system. So
/// does the one that termlens tries first to learn whether it can rely on
/// that, `/dev/null/x`.
#[test]
fn posix_spawn_reports_a_start_that_failed() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("spawn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let script = |name: &str, text: &str| {
        common::write_script(&dir.join(name), text);
        dir.join(name)
    };
    let plain = dir.join("plain");
    std::fs::write(&plain, "#!/bin/sh\n").expect("a file");
    let too_long = "x".repeat(2 << 20);
    let (_master, _slave, tty) = terminal();
    for (what, file, arg, place, errno) in [
        (
            "nothing below a file",
            "/dev/null/x".into(),
            "",
            &*dir,
            libc::ENOTDIR,
        ),
        ("no such file", dir.join("gone"), "", &*dir, libc::ENOENT),
        ("no executable bit", plain, "", &*dir, libc::EACCES),
        ("a directory", dir.clone(), "", &*dir, libc::EACCES),
        (
            "no such interpreter",
            script("lost", "#!/nowhere/sh\n"),
            "",
            &*dir,
            libc::ENOENT,
        ),
        (
            "no #! line",
            script("bare", "exit 0\n"),
            "",
            &*dir,
            libc::ENOEXEC,
        ),
        (
            "an argument too long",
            "/bin/sh".into(),
            &*too_long,
            &*dir,
            libc::E2BIG,
        ),
        (
            "no such directory",
            "/bin/sh".into(),
            "",
            Path::new("/nowhere"),
            libc::ENOENT,
        ),
    ] {
        match start(&file, &[arg], place, &tty) {
            Ok(pid) => {
                drop(Child(pid));
                panic!("{what}: it is said to have started");
            }
            Err(error) => assert_eq!(error.raw_os_error(), Some(errno), "{what}: {error}"),
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
