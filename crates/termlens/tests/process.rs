//! Process ergonomics: working directory, pid, signals, and the per-call
//! wait timeout.

use std::time::{Duration, Instant};

#[cfg(unix)]
use termlens::Signal;
use termlens::{Error, Key, Terminal};

mod common;

/// The `emit` fixture; steps are documented in `fixtures/emit/src/main.rs`.
fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(Terminal::builder().timeout(Duration::from_secs(10)), steps)
}

/// `to` relative to `from`, both absolute: `..` for each component of
/// `from` past the common prefix, then the rest of `to`.
#[cfg(unix)]
fn relative_path(from: &std::path::Path, to: &std::path::Path) -> std::path::PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = std::path::PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for part in &to[common..] {
        out.push(part);
    }
    out
}

/// A relative `current_dir` is the test process's, and a relative program
/// path then resolves inside it. Handed to the PTY layer relative, the
/// directory was applied twice — joined onto `./emit`, then entered by the
/// child before exec — so the exec looked for `dir/./emit` from inside
/// `dir`, and the child died of a Rust runtime abort it could not report.
/// Seen through `termlens inspect --cwd ./examples ./myapp`.
///
/// The scratch directory sits deeper than the test's own working directory
/// so that the doubled path cannot land back on it: a directory as deep as
/// this one, such as `target/debug` beside `crates/termlens`, maps onto
/// itself and hid the bug. The test checks that before it trusts a pass.
/// Unix-only, as the CLI's relative-program test is: the fixture is
/// linked in, and the program path is spelled the Unix way.
#[cfg(unix)]
#[test]
fn a_relative_current_dir_is_the_test_process_s_and_a_relative_program_resolves_in_it(
) -> termlens::Result<()> {
    let emit = common::fixture_bin("emit").canonicalize()?;
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("relative-cwd-{}", std::process::id()))
        .join("a")
        .join("b");
    std::fs::create_dir_all(&scratch)?;
    let scratch = scratch.canonicalize()?;
    let link = scratch.join("emit");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&emit, &link)?;

    let here = std::env::current_dir()?.canonicalize()?;
    let relative = relative_path(&here, &scratch);
    assert!(
        relative.is_relative() && relative.join("emit").is_file(),
        "{} from {}",
        relative.display(),
        here.display()
    );
    assert!(
        !scratch.join(&relative).join("emit").exists(),
        "applied twice, {} still finds the program, so this test could not fail",
        relative.display()
    );

    let mut t = Terminal::builder()
        // A path that wraps is not found, and a checkout can be anywhere.
        .size(400, 5)
        .timeout(Duration::from_secs(10))
        .current_dir(&relative)
        .args(["--cwd", "--wait"])
        .spawn("./emit")?;
    // `--cwd` prints the directory as the kernel put the process there.
    t.wait_until(|s| s.contains(scratch.to_str().expect("utf-8 scratch directory")))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    let _ = std::fs::remove_dir_all(
        scratch
            .parent()
            .and_then(std::path::Path::parent)
            .expect("the scratch root"),
    );
    Ok(())
}

/// A program that exists but cannot be executed is a spawn error naming what
/// is missing, not a child dead of SIGABRT (#563). The PTY layer closed the
/// pipe std reports a failed exec through, so the child aborted writing to
/// it and `spawn` returned `Ok`. The usual culprit is the interpreter a
/// script's `#!` line names. The sneakiest is the `\r` that CRLF line
/// endings leave on it, which the message shows escaped. The messages keep
/// the prefix the skill's failure table promises.
#[cfg(unix)]
#[test]
fn a_script_whose_interpreter_cannot_run_fails_to_spawn_and_names_it() -> termlens::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("exec-failure-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let refused = |name: &str, script: &str, mode: u32| -> termlens::Result<String> {
        let path = scratch.join(name);
        common::write_script(&path, script);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))?;
        match Terminal::builder()
            .timeout(Duration::from_secs(10))
            .spawn(&path)
        {
            Ok(_) => panic!("{name}: spawned, and its interpreter cannot run"),
            Err(Error::Spawn { reason, .. }) => Ok(reason),
            Err(other) => panic!("{name}: not a spawn error: {other}"),
        }
    };
    for (name, script, culprit) in [
        (
            "missing",
            "#!/nonexistent/interpreter\necho unreachable\n",
            r#"its #! interpreter "/nonexistent/interpreter" does not exist"#,
        ),
        (
            "crlf",
            "#!/bin/sh\r\necho unreachable\r\n",
            r#"its #! interpreter "/bin/sh\r" does not exist"#,
        ),
    ] {
        let reason = refused(name, script, 0o755)?;
        assert!(
            reason.starts_with("cannot execute ") && reason.ends_with(culprit),
            "{name}: the message must name the interpreter: {reason}"
        );
    }
    // An interpreter that is there but is not a program is named as well.
    // The kernel's EACCES alone would blame the script, which can be run.
    let plain = scratch.join("plain-text");
    std::fs::write(&plain, "not a program\n")?;
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644))?;
    let reason = refused(
        "plain-interpreter",
        &format!("#!{}\n", plain.display()),
        0o755,
    )?;
    assert!(
        reason.ends_with(&format!(
            "its #! interpreter {plain:?} is not an executable file"
        )),
        "{reason}"
    );
    // A script that may be run but not read cannot show its `#!` line, so
    // the message names both suspects rather than guessing the loader. Root
    // reads it anyway, and the interpreter is named outright.
    let reason = refused("execute-only", "#!/nonexistent/interpreter\n", 0o111)?;
    assert!(reason.contains("#! interpreter"), "{reason}");
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

/// A script without a `#!` line runs, as it does in a shell. The kernel
/// refuses to execute it, and it is the C library's `execvp` that hands such
/// a file to `/bin/sh`. `posix_spawn` and `execve` do not, so termlens has to
/// (#1003).
///
/// It may carry data behind its last line, as a self-extracting archive does.
#[cfg(unix)]
#[test]
fn a_script_without_an_interpreter_line_is_run_by_the_shell() -> termlens::Result<()> {
    let dir = helper_dir("no-interpreter-line")?;
    let script = r#"echo "ran as $0 with $# arguments: $1, $2"\nread _\nexit 7\n"#;
    write_bytes(&dir.join("script"), script);
    write_bytes(&dir.join("archive"), &format!(r"{script}\000\001\000"));
    for name in ["./script", "./archive"] {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .size(250, 5)
            .current_dir(&dir)
            .args(["one", "two words"])
            .spawn(name)?;
        t.wait_until(|s| s.contains(&format!("{name} with 2 arguments: one, two words")))?;
        t.send(Key::Enter)?;
        assert_eq!(t.wait_exit()?.code(), Some(7), "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Write an executable file whose bytes are spelled as `printf` spells them
/// (`\177ELF`), for the reason that `common::write_script` gives.
#[cfg(unix)]
fn write_bytes(path: &std::path::Path, spelled: &str) {
    let status = std::process::Command::new("sh")
        .args(["-c", r#"printf "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(spelled)
        .status()
        .expect("sh runs");
    assert!(status.success(), "writing {} failed", path.display());
}

/// The reason `spawn` gives for a program that cannot run. That it starts is
/// a failure of the test, which shows what became of it.
#[cfg(unix)]
fn refusal(builder: termlens::TerminalBuilder, program: impl AsRef<std::ffi::OsStr>) -> String {
    let program = program.as_ref();
    match builder.timeout(Duration::from_secs(10)).spawn(program) {
        Err(Error::Spawn { reason, .. }) => reason,
        Err(other) => panic!("{program:?}: not a spawn error: {other}"),
        Ok(mut t) => {
            let status = t.wait_exit();
            panic!("{program:?} started: {status:?}\n{}", t.screen())
        }
    }
}

/// That a program is not installed is the most common reason for a start that
/// fails, and the first line of the error gives it. It is the only line that
/// many logs show. The PTY layer's own text has several, and its first one
/// ended in "because:".
#[cfg(unix)]
#[test]
fn a_program_that_is_not_on_path_is_an_error_of_one_line() -> termlens::Result<()> {
    let dir = helper_dir("not-on-path")?;
    std::fs::create_dir_all(dir.join("a folder"))?;
    std::fs::write(dir.join("plain"), "no program")?;
    let path = std::env::join_paths([&dir, std::path::Path::new("/no/such\nfolder")]);
    let path = path.expect("no colon in either");
    let shown = dir.display();
    for (name, named, there) in [
        ("missing", "missing", String::new()),
        ("two\nlines", r"two\nlines", String::new()),
        (
            "plain",
            "plain",
            format!("; {shown}/plain is not executable"),
        ),
        (
            "a folder",
            "a folder",
            format!("; {shown}/a folder is a directory"),
        ),
    ] {
        assert_eq!(
            refusal(Terminal::builder().env("PATH", &path), name),
            format!("there is no program `{named}` on PATH{there} (PATH is {path:?})")
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A file that this machine cannot execute does not start (#1002). The
/// C library hands whatever the kernel does not know to the shell, binaries
/// too. So a program built for another processor "started" and ended with a
/// syntax error of the shell. An empty one, as an interrupted build leaves
/// it, even ended with exit code 0, and a test that asked no more passed.
#[cfg(unix)]
#[test]
fn a_file_that_is_no_program_for_this_machine_does_not_start() -> termlens::Result<()> {
    let dir = helper_dir("no-program")?;
    // The header of a 64-bit ELF program for a processor that nobody made.
    // (A real one may run here after all, through qemu.)
    let zeros = |n: usize| r"\000".repeat(n);
    let foreign = format!(
        r"\177ELF\002\001\001{}\002\000\177\177\001{}",
        zeros(9),
        zeros(43)
    );
    write_bytes(&dir.join("foreign"), &foreign);
    write_bytes(&dir.join("empty"), "");
    write_bytes(
        &dir.join("script"),
        &format!("#!{}\\necho ran\\n", dir.join("empty").display()),
    );
    for (name, hint) in [
        ("foreign", "built for another processor"),
        ("empty", "the file is empty"),
        ("script", "its #! interpreter"),
    ] {
        let in_dir = || Terminal::builder().current_dir(&dir);
        let mut reasons = vec![
            refusal(in_dir(), format!("./{name}")),
            refusal(Terminal::builder().env("PATH", &dir), name),
        ];
        for program in common::each_way(&dir.join(name)) {
            reasons.push(refusal(in_dir(), &program.name));
        }
        for reason in reasons {
            assert!(
                reason.starts_with("cannot execute ")
                    && reason.contains("Exec format error")
                    && reason.contains(hint),
                "{name}: {reason}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A program that is there is not said to be missing (#1002). For `./x` and
/// for an absolute path the PTY layer's own search came first, which takes
/// whatever it cannot look at for "does not exist": a file behind a directory
/// that may not be entered, or a link that leads to itself.
#[cfg(unix)]
#[test]
fn a_program_that_cannot_be_reached_says_what_the_system_says() -> termlens::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    /// `cargo clean` cannot delete a directory that is locked, so it is opened
    /// again however the test ends.
    struct Unlock(std::path::PathBuf);
    impl Drop for Unlock {
        fn drop(&mut self) {
            let open = std::fs::Permissions::from_mode(0o755);
            let _ = std::fs::set_permissions(&self.0, open);
        }
    }

    let dir = helper_dir("unreachable")?;
    let mode = |name: &str, mode| {
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(mode))
    };
    std::fs::create_dir_all(dir.join("sub/locked"))?;
    for name in ["sub/locked/prog", "sub/plain"] {
        common::write_script(&dir.join(name), "#!/bin/sh\necho unreachable\n");
    }
    mode("sub/plain", 0o644)?;
    let locked = Unlock(dir.join("sub/locked"));
    mode("sub/locked", 0o600)?;
    std::os::unix::fs::symlink("loop", dir.join("sub/loop"))?;
    // Root may enter every directory.
    let root = std::fs::metadata(dir.join("sub/locked/prog")).is_ok();

    // In the words of this system, which differ a little.
    let says = |errno| std::io::Error::from_raw_os_error(errno).to_string();
    for (name, expected) in [
        ("sub/locked/prog", says(libc::EACCES)),
        ("sub/loop", says(libc::ELOOP)),
        (
            "sub/plain",
            format!("it is not executable: {}", says(libc::EACCES)),
        ),
        ("sub/locked", "it is a directory".to_owned()),
        ("sub/missing", says(libc::ENOENT)),
    ] {
        if root && name == "sub/locked/prog" {
            eprintln!("run as root, so {name} can be reached and says nothing here");
            continue;
        }
        for program in [
            name.to_owned(),
            format!("./{name}"),
            format!("sub/../{name}"),
            dir.join(name).display().to_string(),
        ] {
            let reason = refusal(Terminal::builder().current_dir(&dir), &program);
            assert!(
                reason.starts_with(&format!("cannot execute {}", dir.display()))
                    && reason.ends_with(&expected)
                    && (name == "sub/plain" || !reason.contains("not executable")),
                "{program}: {reason}"
            );
        }
    }
    drop(locked);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A program, and a working directory, can be named by a descriptor of the
/// test process (`/proc/self/fd/9`), as for a program that was built in
/// memory and is in no directory. The child closes its copies of the
/// descriptors before the exec, and must not do so too early (#1003).
#[cfg(target_os = "linux")]
#[test]
fn a_program_and_its_directory_can_be_named_by_a_descriptor() -> termlens::Result<()> {
    use std::os::fd::AsRawFd;

    let dir = helper_dir("by-descriptor")?;
    std::fs::write(dir.join("marker"), b"")?;
    let (program, directory) = (std::fs::File::open("/bin/sh")?, std::fs::File::open(&dir)?);
    let by_descriptor = |file: &std::fs::File| format!("/proc/self/fd/{}", file.as_raw_fd());
    for program in ["sh".to_owned(), by_descriptor(&program)] {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .current_dir(by_descriptor(&directory))
            .args(["-c", "ls; echo done; read _"])
            .spawn(&program)?;
        t.wait_until(|s| s.contains("done"))?;
        assert!(t.screen().contains("marker"), "{program}: {}", t.screen());
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Any exec the kernel refuses is a spawn error carrying its reason, not
/// only a missing interpreter. Every Unix refuses an argument this long,
/// with E2BIG.
#[cfg(unix)]
#[test]
fn an_argument_the_kernel_refuses_is_a_spawn_error_with_its_reason() {
    let spawned = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .args(["-c", "true", &"x".repeat(2 << 20)])
        .spawn("sh");
    // Matched, not unwrapped: the terminal and the error both carry the
    // 2 MiB command line, which a failing assertion would print whole.
    match spawned {
        Ok(_) => panic!("a 2 MiB argument is past every Unix's limit, and it spawned"),
        Err(Error::Spawn { reason, .. }) => {
            assert!(reason.contains("Argument list too long"), "{reason}");
        }
        Err(_) => panic!("not a spawn error"),
    }
}

/// A program named with a directory part is a path from the working
/// directory, as `std::process::Command` and `execvp` take it. The PTY
/// layer's rules searched PATH for `sub/x` and never the directory the test
/// runs in, so `spawn("target/debug/app")` failed with "No viable
/// candidates found in PATH" — or, under `env_clear()`, could not even
/// resolve PATH (#592).
#[cfg(unix)]
#[test]
fn a_program_with_a_directory_part_is_found_from_the_working_directory() -> termlens::Result<()> {
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dir-part-{}", std::process::id()));
    std::fs::create_dir_all(scratch.join("sub"))?;
    common::write_script(
        &scratch.join("sub/x"),
        "#!/bin/sh\necho ran from sub\nread _\n",
    );
    for clear in [false, true] {
        let mut builder = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .current_dir(&scratch);
        if clear {
            builder = builder.env_clear();
        }
        let mut t = builder.spawn("sub/x")?;
        t.wait_until(|s| s.contains("ran from sub"))?;
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success(), "env_clear: {clear}");
    }
    Ok(())
}

/// A program with a directory part that is in the working directory but
/// cannot run, or is not there at all, fails naming the reason the OS gave
/// for that file. The PTY layer was handed the name to search PATH for, so
/// the reason read "No viable candidates found in PATH", which sends the
/// reader to the one place the file was never meant to be: the common case
/// is a `target/debug/app` downloaded as an artifact without its
/// executable bit (#631). A directory is refused by execve(2) with
/// `EACCES` too, and is named as a directory, not as a permission (#839).
#[cfg(unix)]
#[test]
fn a_program_with_a_directory_part_that_cannot_run_names_the_os_s_reason() -> termlens::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dir-part-refused-{}", std::process::id()));
    std::fs::create_dir_all(scratch.join("sub/dir"))?;
    let plain = scratch.join("sub/plain");
    common::write_script(&plain, "#!/bin/sh\necho unreachable\n");
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644))?;
    for (program, reason) in [
        ("sub/plain", "Permission denied"),
        ("sub/missing", "No such file or directory"),
        ("sub/dir", "is a directory"),
    ] {
        for clear in [false, true] {
            let mut builder = Terminal::builder()
                .timeout(Duration::from_secs(10))
                .current_dir(&scratch);
            if clear {
                builder = builder.env_clear();
            }
            match builder.spawn(program) {
                Ok(_) => panic!("{program} spawned, and it cannot run"),
                Err(Error::Spawn { reason: given, .. }) => {
                    let file = scratch.join(program);
                    assert!(
                        given.starts_with(&format!("cannot execute {}: ", file.display()))
                            && given.contains(reason)
                            && !given.contains("PATH"),
                        "{program}, env_clear: {clear}: {given}"
                    );
                }
                Err(other) => panic!("{program}: not a spawn error: {other}"),
            }
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok(())
}

/// A path to a named pipe is refused at once, and the error says what the
/// path is (#951). `execve` refuses one with `EACCES`, and `spawn` looked
/// into the file for a `#!` line to explain that: opening a pipe waits for a
/// writer, so it never returned, and every other spawn and drop in the
/// process waited with it for the lifecycle lock. A pipe without its execute
/// bits gets there only by a name such as `sub/pipe`.
#[cfg(unix)]
#[test]
fn a_named_pipe_is_refused_at_once_and_named_as_one() -> termlens::Result<()> {
    let dir = helper_dir("named-pipe")?;
    std::fs::create_dir_all(dir.join("sub"))?;
    let absolute = dir.join("absolute");
    for (mode, pipe, program) in [
        ("755", "absolute", absolute.as_path()),
        ("755", "dotted", std::path::Path::new("./dotted")),
        ("755", "sub/runnable", std::path::Path::new("sub/runnable")),
        ("644", "sub/plain", std::path::Path::new("sub/plain")),
    ] {
        let pipe = dir.join(pipe);
        let made = std::process::Command::new("mkfifo")
            .args(["-m", mode])
            .arg(&pipe)
            .status()?;
        assert!(made.success(), "mkfifo: {made}");
        let (done, outcome) = std::sync::mpsc::channel();
        let (at, name) = (dir.clone(), program.to_owned());
        std::thread::spawn(move || {
            let spawned = Terminal::builder().current_dir(at).spawn(&name);
            let _ = done.send(spawned.map(drop).map_err(|error| error.to_string()));
        });
        // A spawn that hangs would never answer, so how long this waits only
        // has to be more than a busy machine takes to answer.
        let Ok(outcome) = outcome.recv_timeout(Duration::from_secs(20)) else {
            // Opening the other end lets go of the spawn, and of the lock
            // every other test in this binary needs.
            let _ = std::fs::OpenOptions::new().write(true).open(&pipe);
            panic!("the spawn of {} did not return", program.display());
        };
        let given = outcome.expect_err("a named pipe is no program");
        assert!(
            given.contains("cannot execute") && given.ends_with("it is a named pipe"),
            "{}, mode {mode}: {given}",
            program.display()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A child that ignores the hang-up is gone all the same once `drop`
/// returns: it gets the hang-up's grace, then SIGKILL. `drop` now stops the
/// child itself, outside the lifecycle lock (#589), and must still not
/// leave one behind.
#[cfg(unix)]
#[test]
fn drop_stops_a_child_that_ignores_the_hangup() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .args([
            "-c",
            "trap '' HUP; echo ready; while :; do sleep 0.05; done",
        ])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("ready"))?;
    let pid = t.pid().expect("a pid").to_string();
    drop(t);
    let alive = std::process::Command::new("kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()?
        .success();
    assert!(!alive, "pid {pid} outlived the drop");
    Ok(())
}

/// Start, in the background of a `sh` script, a helper that stays in the
/// child's process group and ignores the hang-up, as a `nohup`ed one does.
/// It prints `helper:<pid>;` once it ignores it, then waits for a file
/// named `go` in the working directory, makes one named `seen`, and sleeps.
#[cfg(unix)]
const HUP_PROOF_HELPER: &str = "sh -c 'trap \"\" HUP; echo \"helper:$$;\"; \
     while [ ! -e go ]; do sleep 0.02; done; : > seen; exec sleep 120' &";

/// A helper started with [`HUP_PROOF_HELPER`], killed when this goes out of
/// scope if it is still running, so a failing test leaves nothing behind.
#[cfg(unix)]
struct Helper {
    pid: String,
    dir: std::path::PathBuf,
}

/// The pid a [`HUP_PROOF_HELPER`] printed, once it has printed all of it.
#[cfg(unix)]
fn helper_pid(text: &str) -> Option<&str> {
    text.split("helper:")
        .nth(1)?
        .split_once(';')
        .map(|(pid, _)| pid)
}

#[cfg(unix)]
impl Helper {
    /// Wait for the helper `t` started, in `dir`, to say it ignores the
    /// hang-up, and read its pid off the screen.
    fn armed(t: &mut Terminal, dir: &std::path::Path) -> termlens::Result<Helper> {
        t.wait_until(|s| helper_pid(&s.text()).is_some())?;
        let pid = helper_pid(&t.screen().text())
            .expect("the helper printed its pid")
            .to_owned();
        assert!(pid.parse::<u32>().is_ok(), "pid {pid:?}");
        Ok(Helper {
            pid,
            dir: dir.to_owned(),
        })
    }

    /// Whether the helper runs: its pid names a process that is no zombie
    /// and is still `sh` or the `sleep` it becomes, not whatever reused it.
    fn running(&self) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=,comm=", "-p", &self.pid])
            .output()
            .expect("ps runs");
        let line = String::from_utf8_lossy(&out.stdout);
        let mut fields = line.split_whitespace();
        let (Some(stat), Some(comm)) = (fields.next(), fields.next()) else {
            return false;
        };
        !stat.starts_with('Z') && (comm.ends_with("sleep") || comm.ends_with("sh"))
    }

    /// Wait until the helper is gone, or [`GROUP_DEADLINE`] passes:
    /// whether it went. The kill is sent before `drop` returns, but the
    /// helper dies, and is reaped by whoever adopted it, in its own time.
    fn gone(&self) -> bool {
        let deadline = Instant::now() + GROUP_DEADLINE;
        while self.running() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// Whether the helper still runs code: told to go on, it answers within
    /// [`GROUP_DEADLINE`]. A process with a SIGKILL pending runs no more of
    /// its own code, so an answer after `drop` returned shows that `drop`
    /// sent it none.
    fn answers(&self) -> termlens::Result<bool> {
        std::fs::write(self.dir.join("go"), b"")?;
        let deadline = Instant::now() + GROUP_DEADLINE;
        while !self.dir.join("seen").exists() {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::yield_now();
        }
        Ok(true)
    }
}

#[cfg(unix)]
impl Drop for Helper {
    fn drop(&mut self) {
        if self.running() {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &self.pid])
                .status();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// How long a helper gets to die after `drop`, or to answer.
#[cfg(unix)]
const GROUP_DEADLINE: Duration = Duration::from_secs(10);

/// A directory of the test's own for a helper's files.
#[cfg(unix)]
fn helper_dir(name: &str) -> termlens::Result<std::path::PathBuf> {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// `sh -c script`, with `dir` as its working directory.
#[cfg(unix)]
fn sh_in(dir: &std::path::Path, script: &str) -> termlens::Result<Terminal> {
    Terminal::builder()
        .timeout(Duration::from_secs(10))
        .current_dir(dir)
        .args(["-c", script])
        .spawn("sh")
}

/// A member of the child's process group that ignores the hang-up is gone
/// once `drop` returns, as the child is (#714). It kept running, on a PTY
/// nobody held, because teardown signalled the child alone: the hang-up,
/// and the kernel's own as the session leader exits, reach the group, and
/// the helper ignores both. Both ways the child can still be running at
/// the drop: it dies of the hang-up, which the group is sent, and then the
/// group is killed; or it ignores the hang-up too, outlives the grace, and
/// the group is killed with it.
#[cfg(unix)]
#[test]
fn drop_stops_a_hangup_ignoring_helper_in_the_child_s_group() -> termlens::Result<()> {
    for (case, child) in [("dies", "read _"), ("ignores", "trap '' HUP; read _")] {
        let dir = helper_dir(&format!("group-running-{case}"))?;
        let mut t = sh_in(&dir, &format!("{HUP_PROOF_HELPER} {child}"))?;
        let helper = Helper::armed(&mut t, &dir)?;
        drop(t);
        assert!(
            helper.gone(),
            "helper {} outlived the drop of a child that {case} on the hang-up",
            helper.pid
        );
    }
    Ok(())
}

/// [`HUP_PROOF_HELPER`]'s body as a script, for a shell with job control
/// to start as a job: `sh job.sh &` puts it in a process group of its own,
/// in the child's session, and `$$` in it is its own pid.
#[cfg(unix)]
const HUP_PROOF_JOB: &str = "trap '' HUP; echo \"helper:$$;\"; \
     while [ ! -e go ]; do sleep 0.02; done; : > seen; exec sleep 120\n";

/// A job a shell with job control started is in a process group of its
/// own, which the kernel's hang-up as the session leader exits never
/// reaches: only the foreground group is hung up. One that ignores
/// `SIGHUP` ran on after the drop, on a PTY nobody held (#835). Here the
/// shell is `sh` after `set -m`.
#[cfg(unix)]
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "a job in a group of its own outlives the drop off Linux (docs/LIMITATIONS.md, #835)"
)]
fn drop_stops_a_hangup_ignoring_job_of_a_job_control_shell() -> termlens::Result<()> {
    let dir = helper_dir("session-set-m")?;
    std::fs::write(dir.join("job.sh"), HUP_PROOF_JOB)?;
    let mut t = sh_in(&dir, "set -m; sh job.sh & read _")?;
    // Dropped, and so killed, whatever the assertion below decides.
    let helper = Helper::armed(&mut t, &dir)?;
    assert_ne!(
        process_group(&helper.pid),
        process_group(&t.pid().expect("a pid").to_string()),
        "the job has a process group of its own, or this proves nothing"
    );
    drop(t);
    assert!(
        helper.gone(),
        "job {} outlived the drop of a `set -m` shell",
        helper.pid
    );
    Ok(())
}

/// The same where the kernel does not say which session or group a process is
/// in, as the filter of a sandbox can have it: the files under `/proc` say it
/// too (#1008).
#[cfg(target_os = "linux")]
#[test]
fn drop_stops_a_job_where_the_kernel_does_not_say_whose_it_is() -> termlens::Result<()> {
    for (call, number) in [("getsid", libc::SYS_getsid), ("getpgid", libc::SYS_getpgid)] {
        let dir = helper_dir(&format!("session-no-{call}"))?;
        std::fs::write(dir.join("job.sh"), HUP_PROOF_JOB)?;
        let mut t = sh_in(&dir, "set -m; sh job.sh & read _")?;
        let helper = Helper::armed(&mut t, &dir)?;
        let refused = std::thread::spawn(move || {
            let refused = common::refuse(number, libc::EPERM);
            drop(t);
            refused
        });
        if !refused.join().expect("the drop does not panic") {
            return Ok(()); // no filter allowed here, so nothing to see
        }
        assert!(
            helper.gone(),
            "job {} outlived a drop that may not call {call}",
            helper.pid
        );
    }
    Ok(())
}

/// The same with an interactive `bash`, the shell a suite most often
/// drives with job control: the job is typed at its prompt (#835).
///
/// Such a shell saves its history when it is hung up, and cuts the file to 500
/// lines if no `~/.bashrc` tells it otherwise. So it gets a file of its own, or
/// each run would push a line out of the history of whoever runs the tests.
#[cfg(unix)]
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "a job in a group of its own outlives the drop off Linux (docs/LIMITATIONS.md, #835)"
)]
fn drop_stops_a_hangup_ignoring_job_an_interactive_shell_started() -> termlens::Result<()> {
    let dir = helper_dir("session-bash-i")?;
    std::fs::write(dir.join("job.sh"), HUP_PROOF_JOB)?;
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .current_dir(&dir)
        .env("PS1", "ready> ")
        .env("HOME", &dir)
        .env("HISTFILE", dir.join("history"))
        .args(["--norc", "--noprofile", "-i"])
        .spawn("bash")?;
    t.wait_until(|s| s.contains("ready>"))?;
    t.send_str("sh job.sh &")?;
    t.send(Key::Enter)?;
    let helper = Helper::armed(&mut t, &dir)?;
    assert_ne!(
        process_group(&helper.pid),
        process_group(&t.pid().expect("a pid").to_string()),
        "the job has a process group of its own, or this proves nothing"
    );
    drop(t);
    assert!(
        helper.gone(),
        "job {} outlived the drop of an interactive bash",
        helper.pid
    );
    Ok(())
}

/// A program that saves its state as its terminal closes: its hang-up
/// handler takes 20 ms, and then writes a file named `saved`. It ignores a
/// second hang-up meanwhile, the kernel's own as the session leader exits.
/// Until then it waits with `wait`, which a signal ends at once: a shell
/// runs a trap only when the command before is over, and the shortest
/// `sleep` can take a macOS runner 180 ms, of the 200 that a drop gives.
#[cfg(unix)]
const SAVES_ON_HUP: &str = "trap 'trap \"\" HUP; sleep 0.02; echo state > saved; exit 0' HUP; \
     echo up; while :; do sleep 5 & wait; done\n";

/// Whether `program` saves its state after `hang_up`: once in 25 tries,
/// since on a machine too busy to run it the handler can need more than the
/// 200 ms a drop gives it. Five in a row did on a macOS runner; so many
/// outlast the tests beside this one.
#[cfg(unix)]
fn saves_on(
    dir: &std::path::Path,
    program: &str,
    start: &str,
    hang_up: impl Fn(Terminal) -> termlens::Result<()>,
) -> termlens::Result<bool> {
    let saved = dir.join("saved");
    std::fs::write(dir.join("app.sh"), program)?;
    for _ in 0..25 {
        let mut t = sh_in(dir, start)?;
        t.wait_until(|s| s.contains("up"))?;
        hang_up(t)?;
        // Off Linux a job in a group of its own is not waited for, but not
        // killed either.
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if saved.exists() {
                std::fs::remove_file(&saved)?;
                return Ok(true);
            }
            std::thread::yield_now();
        }
    }
    Ok(false)
}

/// A program that saves its state as its terminal closes gets to, however
/// it was started (#920). When a shell started it, the shell is the child:
/// it dies of the hang-up at once, and the grace meant for the handler ended
/// with it. Everything left in the group, and since #835 in the session's
/// other groups, was killed within milliseconds, the program in the middle
/// of its handler.
#[cfg(unix)]
#[test]
fn drop_lets_a_hangup_handler_finish_however_the_program_was_started() -> termlens::Result<()> {
    let dir = helper_dir("hup-handler")?;
    for start in [
        "exec sh app.sh",
        "sh app.sh; true",
        "set -m; sh app.sh; true",
    ] {
        assert!(
            saves_on(&dir, SAVES_ON_HUP, start, |t| {
                drop(t);
                Ok(())
            })?,
            "the program started with `{start}` was killed in its hang-up handler"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The same when the shell is dead by the time of the drop. The kernel
/// hung the program up as the shell exited, and a drop right after killed
/// it without any grace at all.
#[cfg(unix)]
#[test]
fn drop_lets_a_hangup_handler_finish_after_the_shell_died() -> termlens::Result<()> {
    let dir = helper_dir("hup-handler-orphan")?;
    let saved = saves_on(&dir, SAVES_ON_HUP, "sh app.sh; true", |mut t| {
        let pid = t.pid().expect("a pid");
        t.signal(Signal::Hup)?;
        let deadline = Instant::now() + GROUP_DEADLINE;
        while !exited_unreaped(pid) {
            assert!(Instant::now() < deadline, "the shell did not exit");
            std::thread::yield_now();
        }
        drop(t);
        Ok(())
    })?;
    assert!(saved, "the program was killed in its hang-up handler");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Stop the process group that `pid` leads, as Ctrl-Z does, and wait until
/// `pid` is stopped.
///
/// A shell that starts a program with `vfork` waits in the kernel until the
/// new process runs it, and cannot stop before that. If the stop holds the new
/// process up first, the shell waits for ever. So they go on then, and are
/// stopped once more.
#[cfg(unix)]
fn stop_group(pid: &str) {
    let group: libc::pid_t = pid.parse().expect("a pid");
    let tell = |signal| {
        // SAFETY: kill touches no memory, and the group is led by a program of
        // the calling test, which runs until its terminal is dropped.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::kill(-group, signal) };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    };
    let mut told = false;
    let deadline = Instant::now() + GROUP_DEADLINE;
    loop {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .expect("ps runs");
        let stat = String::from_utf8_lossy(&out.stdout);
        if stat.trim_start().starts_with('T') {
            return;
        }
        // macOS says U of a process that waits in the kernel.
        let waits = stat.trim_start().starts_with(['D', 'U']);
        if !told && !waits {
            tell(libc::SIGSTOP);
            told = true;
        } else if told && waits {
            tell(libc::SIGCONT);
            told = false;
        }
        assert!(Instant::now() < deadline, "{pid} did not stop: {stat:?}");
        std::thread::yield_now();
    }
}

/// A program that is stopped as its terminal is dropped gets to save its
/// state like any other (#1000). It handles a hang-up once it goes on, and
/// nobody made it: it was killed when the 200 ms were over. So a drop that
/// took as long does not count here.
#[cfg(unix)]
#[test]
fn drop_lets_the_hangup_handler_of_a_stopped_program_finish() -> termlens::Result<()> {
    let dir = helper_dir("hup-stopped")?;
    let program = SAVES_ON_HUP.replace("echo up", "echo \"up helper:$$;\"");
    let mut starts = vec!["exec sh app.sh"];
    if cfg!(target_os = "linux") {
        // A job, whose shell does not die of the hang-up: from one that does,
        // the kernel itself continues a stopped job.
        starts.push(
            "trap : HUP; set -m; sh app.sh & set +m; \
             while [ ! -e saved ]; do sleep 0.01; done",
        );
    }
    for start in starts {
        let saved = saves_on(&dir, &program, start, |mut t| {
            t.wait_until(|s| helper_pid(&s.text()).is_some())?;
            stop_group(helper_pid(&t.screen().text()).expect("the program printed its pid"));
            let began = Instant::now();
            drop(t);
            if began.elapsed() >= Duration::from_millis(200) {
                let _ = std::fs::remove_file(dir.join("saved"));
            }
            Ok(())
        })?;
        assert!(
            saved,
            "the stopped program started with `{start}` was killed, or not continued at once"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A stopped program that ignores the hang-up is gone all the same.
#[cfg(unix)]
#[test]
fn drop_stops_a_stopped_program_that_ignores_the_hangup() -> termlens::Result<()> {
    let dir = helper_dir("stopped-ignores")?;
    let mut t = sh_in(&dir, HUP_PROOF_JOB)?;
    let program = Helper::armed(&mut t, &dir)?;
    stop_group(&program.pid);
    drop(t);
    assert!(
        program.gone(),
        "the stopped program {} outlived the drop",
        program.pid
    );
    Ok(())
}

/// A program that the test may not signal, as one that `sudo` started, ends
/// with its terminal, for which nobody needs a permission (#1000). The drop
/// closed the terminal only when it had given up waiting for the program: each
/// took two seconds and left a zombie behind. A job of such a program that may
/// be signalled is gone as well.
///
/// A filter stands in for the other user. It answers for the program and for
/// its group, which takes a signal if anyone in it may get it. A security
/// module can allow the question whether a program may be signalled, and then
/// refuse the signal: the last case.
#[cfg(target_os = "linux")]
#[test]
fn drop_ends_a_program_that_may_not_be_signalled() -> termlens::Result<()> {
    for (case, program, group) in [
        ("both", Some(libc::EPERM), libc::EPERM),
        ("program", Some(libc::EPERM), 0),
        ("group", None, libc::EACCES),
    ] {
        let dir = helper_dir(&format!("may-not-signal-{case}"))?;
        std::fs::write(dir.join("job.sh"), HUP_PROOF_JOB)?;
        // It reads nothing, and its terminal echoes nothing: so only the
        // hang-up can end it.
        let mut t = sh_in(&dir, "stty raw -echo; set -m; sh job.sh & exec sleep 120")?;
        let job = Helper::armed(&mut t, &dir)?;
        let id = t.pid().expect("a pid");
        let pid = libc::pid_t::try_from(id).expect("a pid");
        let dropped = std::thread::spawn(move || {
            let mut targets = vec![(-pid, group)];
            targets.extend(program.map(|errno| (pid, errno)));
            let refused = common::refuse_to_signal(&targets);
            let told = (refused && program.is_some()).then(|| t.signal(Signal::Term));
            drop(t);
            (refused, told)
        });
        let (refused, told) = dropped.join().expect("the drop does not panic");
        if !refused {
            return Ok(()); // no filter allowed here, so nothing to see
        }
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "the program is not reaped (signal refused for: {case})"
        );
        assert!(job.gone(), "job {} outlived the drop ({case})", job.pid);
        let error = match told {
            None => continue,
            Some(Err(Error::Io(error))) => error,
            Some(other) => panic!("the program took the signal: {other:?}"),
        };
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        let error = error.to_string();
        assert!(
            error.starts_with("cannot deliver Term to `sh -c stty raw -echo;"),
            "{error}"
        );
    }
    Ok(())
}

/// How a program that is alone in its session waits for the hang-up. On Linux
/// by reading, so that it has no process beside it: the end of one made the
/// drop look at the session again. Elsewhere `sh` can be a bash 3.2, which
/// runs no trap before the `read` is over.
#[cfg(unix)]
const WAITS_ALONE: &str = if cfg!(target_os = "linux") {
    "read _"
} else {
    "while :; do sleep 5 & wait; done"
};

/// The same when the handler leaves the saving to a helper and the program
/// exits at once (#1009). The drop looked for the members of the session
/// before the hang-up only. A program that was alone then was taken to be
/// still alone as it went, and the helper was killed within a millisecond.
#[cfg(unix)]
#[test]
fn drop_lets_a_helper_the_hangup_handler_started_finish() -> termlens::Result<()> {
    let dir = helper_dir("hup-helper")?;
    let program = format!(
        "trap 'trap \"\" HUP; (sleep 0.02; echo state > saved) & exit 0' HUP; \
         echo up; {WAITS_ALONE}\n"
    );
    let saved = saves_on(&dir, &program, "exec sh app.sh", |t| {
        drop(t);
        Ok(())
    })?;
    assert!(saved, "the helper was killed before it had saved");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The reverse: helpers that the handler starts in process groups of their
/// own, and that ignore the hang-up, were never found, and ran on (#1009).
#[cfg(target_os = "linux")]
#[test]
fn drop_stops_a_job_the_hangup_handler_started() -> termlens::Result<()> {
    let dir = helper_dir("hup-job")?;
    std::fs::write(
        dir.join("job.sh"),
        "echo \"helper:$$;\" > new; mv new pid; exec sleep 120\n",
    )?;
    // Once in 25 tries, as in `saves_on`: a handler that the machine has no
    // time for is killed before it has started anything.
    for _ in 0..25 {
        let mut t = sh_in(
            &dir,
            "set -m; trap 'trap \"\" HUP; sh job.sh & exit 0' HUP; echo up; read _",
        )?;
        t.wait_until(|s| s.contains("up"))?;
        drop(t);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if let Ok(pid) = std::fs::read_to_string(dir.join("pid")) {
                let helper = Helper {
                    pid: helper_pid(&pid).expect("the job wrote its pid").to_owned(),
                    dir,
                };
                assert!(
                    helper.gone(),
                    "job {}, started by the handler, outlived the drop",
                    helper.pid
                );
                return Ok(());
            }
            std::thread::yield_now();
        }
    }
    panic!("the handler never started its job");
}

/// Set where this binary is itself the program in a terminal: the file that
/// it locks.
#[cfg(target_os = "linux")]
const MOVES_ON: &str = "TERMLENS_TEST_MOVES_ON";

/// No test, but the program of the one below. Its helper ignores the hang-up,
/// and forks and exits again and again, for a minute at most: so it is a new
/// process each time, in the same group. All of them hold the lock.
#[cfg(target_os = "linux")]
#[test]
fn moves_on_by_fork() {
    let Some(path) = std::env::var_os(MOVES_ON) else {
        return;
    };
    let file = std::fs::File::create(path).expect("the file to lock");
    let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
    // SAFETY: after the `fork` in this process, which has other threads, the
    // child calls nothing but signal, time, usleep, fork and _exit, none of
    // which can wait for a lock that one of those held.
    #[allow(unsafe_code)]
    unsafe {
        assert_eq!(libc::flock(fd, libc::LOCK_EX), 0);
        if libc::fork() == 0 {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            let end = libc::time(std::ptr::null_mut()) + 60;
            while libc::time(std::ptr::null_mut()) < end {
                libc::usleep(100);
                if libc::fork() != 0 {
                    libc::_exit(0);
                }
            }
            libc::_exit(0);
        }
    }
    println!("up");
    std::thread::sleep(Duration::from_secs(60));
}

/// A look at the session can miss a helper that moves on by `fork`: it is gone
/// when it is asked about, and its successor was not listed yet. The group is
/// killed even if nobody was found in it, and the kernel misses nobody (#1008).
#[cfg(target_os = "linux")]
#[test]
fn drop_stops_a_helper_that_moves_on_by_fork() -> termlens::Result<()> {
    let dir = helper_dir("moves-on")?;
    let lock = dir.join("lock");
    for _ in 0..5 {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .env(MOVES_ON, &lock)
            .args(["--exact", "moves_on_by_fork", "--nocapture"])
            .spawn(std::env::current_exe()?)?;
        t.wait_until(|s| s.contains("up"))?;
        drop(t);
        let file = std::fs::File::open(&lock)?;
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        let deadline = Instant::now() + GROUP_DEADLINE;
        // SAFETY: `file` is open for the whole loop, and flock touches no
        // memory.
        #[allow(unsafe_code)]
        while unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            assert!(Instant::now() < deadline, "the helper outlived the drop");
            std::thread::yield_now();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The process group of `pid`, as `ps` reports it.
#[cfg(unix)]
fn process_group(pid: &str) -> String {
    let out = std::process::Command::new("ps")
        .args(["-o", "pgid=", "-p", pid])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The same once the child has exited, and no wait has reaped it: it is a
/// zombie, which holds the group's id, so the group is killed and the
/// child reaped. Teardown used to reap such a child first and then signal
/// nothing at all.
#[cfg(unix)]
#[test]
fn drop_stops_a_hangup_ignoring_helper_after_the_child_exited_unreaped() -> termlens::Result<()> {
    let dir = helper_dir("group-exited")?;
    let mut t = sh_in(&dir, &format!("{HUP_PROOF_HELPER} read _"))?;
    let helper = Helper::armed(&mut t, &dir)?;
    let pid = t.pid().expect("a pid");
    t.send(Key::Enter)?;
    let deadline = Instant::now() + GROUP_DEADLINE;
    while !exited_unreaped(pid) {
        assert!(Instant::now() < deadline, "the child did not exit");
        std::thread::yield_now();
    }
    drop(t);
    assert!(
        helper.gone(),
        "helper {} outlived the drop of an exited child",
        helper.pid
    );
    Ok(())
}

/// An error that says how the program ended has only looked (#996). A drop
/// stops what an ended program left behind as long as nobody has reaped the
/// program, so a helper that ignores the hang-up is gone after it, as above.
#[cfg(unix)]
#[test]
fn an_error_that_says_how_the_program_ended_leaves_its_helper_to_the_drop() -> termlens::Result<()>
{
    type Call = fn(&mut Terminal) -> termlens::Result<()>;
    let calls: [(&str, Call); 2] = [
        ("wait", |t| t.wait_until(|_| false).map(drop)),
        ("send", |t| t.send(Key::Enter)),
    ];
    for (name, call) in calls {
        let dir = helper_dir(&format!("group-after-error-{name}"))?;
        // It lets go of the terminal once it has printed its pid, which
        // would not close for the program's end otherwise.
        let start = HUP_PROOF_HELPER.replace("while", "exec <&- >&- 2>&-; while");
        let mut t = sh_in(&dir, &format!("{start} read _; exit 3"))?;
        let helper = Helper::armed(&mut t, &dir)?;
        t.send(Key::Enter)?;
        let deadline = Instant::now() + GROUP_DEADLINE;
        let error = loop {
            match call(&mut t) {
                Err(error) => break error,
                Ok(()) => assert!(Instant::now() < deadline, "the child did not exit"),
            }
            std::thread::yield_now();
        };
        assert!(
            error.to_string().contains("has ended: exit code 3"),
            "{name}: {error}"
        );
        drop(t);
        assert!(
            helper.gone(),
            "helper {} outlived the drop after a failed {name}",
            helper.pid
        );
    }
    Ok(())
}

/// Whether `pid`, this process's own unreaped child, has exited, asked so
/// that it stays unreaped.
#[cfg(unix)]
fn exited_unreaped(pid: u32) -> bool {
    // id_t is u32 on Linux and macOS, but i32 on illumos and Solaris.
    #[allow(clippy::useless_conversion)]
    let id = libc::id_t::try_from(pid).expect("a child pid, which came from a pid_t, fits in id_t");
    // SAFETY: waitid only writes the zeroed siginfo_t it is handed, which
    // outlives the call, and si_pid reads a field of that same value.
    #[allow(unsafe_code)]
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        info.si_pid() != 0
    }
}

/// After `wait_exit` the child is reaped, and its pid, and the group's id,
/// may be another process's: `drop` signals nothing, and the helper runs
/// on. A helper meant to outlive the terminal leaves the group with
/// `setsid`; one that does not lives only as long as `wait_exit` is not
/// called.
#[cfg(unix)]
#[test]
fn drop_after_wait_exit_signals_nothing() -> termlens::Result<()> {
    let dir = helper_dir("group-reaped")?;
    let mut t = sh_in(&dir, &format!("{HUP_PROOF_HELPER} read _"))?;
    let helper = Helper::armed(&mut t, &dir)?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    drop(t);
    assert!(
        helper.answers()?,
        "helper {} was signalled after the reap",
        helper.pid
    );
    Ok(())
}

/// A helper that keeps the terminal open costs `wait_exit` the half second
/// it always gave one, whatever it does there: wait for input, print now and
/// then, or print on and on, so that there is always more to read. The wait
/// lasts longer only for output that was on its way at the exit (#921).
#[cfg(unix)]
#[test]
fn a_helper_that_keeps_the_terminal_open_does_not_hold_wait_exit_up() -> termlens::Result<()> {
    // Each ends once the terminal is gone and a read or a write fails.
    for (does, helper) in [
        ("waits for input", "read _ <&1"),
        (
            "prints now and then",
            "n=0; while [ $n -lt 1500 ] && echo tick; do n=$((n + 1)); sleep 0.02; done",
        ),
        ("prints on and on", "exec yes"),
    ] {
        let script = format!("trap '' HUP; ({helper}) & echo last words; exit 0");
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(20))
            .args(["-c", script.as_str()])
            .spawn("sh")?;
        let started = Instant::now();
        assert!(t.wait_exit()?.success());
        let took = started.elapsed();
        assert!(
            took < Duration::from_secs(10),
            "a helper that {does}: {took:?}"
        );
        let screen = t.screen();
        assert!(
            does == "prints on and on" || screen.full_text().contains("last words"),
            "a helper that {does}: {screen}"
        );
    }
    Ok(())
}

/// A NUL byte ends a text for the system. So none can be in an argument or in a
/// variable, and `spawn` says so, and does not blame the program.
#[test]
fn a_nul_byte_is_refused() {
    for builder in [
        Terminal::builder().env("A", "a\0b"),
        Terminal::builder().env("A\0B", "b"),
        Terminal::builder().arg("a\0b"),
    ] {
        let refused = match builder.spawn(common::fixture_bin("emit")) {
            Ok(_) => panic!("spawned"),
            Err(Error::Spawn { reason, .. }) => reason,
            Err(other) => panic!("not a spawn error: {other}"),
        };
        assert!(
            refused.contains("nul byte") && !refused.contains("cannot execute"),
            "{refused}"
        );
    }
}

/// A failure before the exec reads as std reports it, and does not blame a
/// program that is fine. A working directory that cannot be entered fails in the
/// child, before the exec, and the directory is named.
#[cfg(unix)]
#[test]
fn a_failure_before_the_exec_does_not_blame_the_program() -> termlens::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    use termlens::TerminalBuilder;

    let reason =
        |builder: TerminalBuilder| match builder.timeout(Duration::from_secs(10)).spawn("sh") {
            Ok(_) => panic!("spawned"),
            Err(Error::Spawn { reason, .. }) => reason,
            Err(other) => panic!("not a spawn error: {other}"),
        };
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("unenterable-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o600))?;
    // Root enters any directory, and then there is nothing to refuse.
    let refused = std::fs::metadata(scratch.join("probe"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    let chdir = refused.then(|| reason(Terminal::builder().current_dir(&scratch)));
    std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700))?;
    let _ = std::fs::remove_dir_all(&scratch);
    if let Some(chdir) = chdir {
        assert!(
            chdir.starts_with("cannot enter ") && chdir.contains("unenterable-"),
            "{chdir}"
        );
    }
    Ok(())
}

#[test]
fn current_dir_runs_the_child_where_asked() -> termlens::Result<()> {
    // Canonicalize: /tmp is a symlink on macOS and `--cwd` reports the real
    // path the kernel put the process in.
    let dir = std::env::temp_dir().canonicalize()?;
    let mut t = common::spawn_emit(
        Terminal::builder()
            .timeout(Duration::from_secs(10))
            .current_dir(&dir),
        &["in ", "--cwd", "--wait"],
    )?;
    // On Windows that begins with `\\?\`. termlens takes it away, as
    // `std::process::Command` does.
    let dir = dir.to_str().expect("utf-8 temp dir");
    let shown = format!("in {}", dir.strip_prefix(r"\\?\").unwrap_or(dir));
    t.wait_until(|s| s.contains(&shown))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn pid_reports_the_direct_child() -> termlens::Result<()> {
    let mut t = emit(&["pid:", "--pid", ";", "--wait"])?;
    let pid = t.pid().expect("unix reports pids");
    // The fixture's own id is the exact process the harness spawned.
    t.wait_until(|s| s.contains(&format!("pid:{pid};")))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg(unix)]
fn signal_term_exercises_the_graceful_shutdown_path() -> termlens::Result<()> {
    let mut t = emit(&["--on-term", "got-term", "7", "ready", "--idle"])?;
    t.wait_until(|s| s.contains("ready"))?;

    t.signal(Signal::Term)?;
    t.wait_until(|s| s.contains("got-term"))?;
    let status = t.wait_exit()?;
    assert_eq!(status.code(), Some(7), "status: {status}");
    assert_eq!(status.signal(), None, "trapped, not killed: {status}");
    Ok(())
}

#[test]
#[cfg(unix)]
fn every_signal_variant_reaches_the_child() -> termlens::Result<()> {
    for (signal, expected) in [
        (Signal::Int, "Interrupt"),
        (Signal::Term, "Terminated"),
        (Signal::Hup, "Hangup"),
        (Signal::Quit, "Quit"),
        (Signal::Usr1, "User defined signal 1"),
        (Signal::Usr2, "User defined signal 2"),
        (Signal::Kill, "Killed"),
    ] {
        let mut t = emit(&["READY", "--wait"])?;
        t.wait_until(|s| s.contains("READY"))?;
        t.signal(signal)?;
        let status = t.wait_exit()?;
        let actual = status.signal().expect("signal should terminate child");
        assert!(actual.contains(expected), "{signal:?}: {status}");
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn signal_after_reap_is_a_typed_error_not_a_stray_kill() {
    let mut t = emit(&["--exit", "0"]).unwrap();
    t.wait_exit().unwrap();

    let err = t.signal(Signal::Term).unwrap_err();
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(
        err.to_string().contains("the program has ended: "),
        "unhelpful message: {err}"
    );
}

/// A signal to a program that has exited by itself is refused before
/// anything has waited for the exit, too (#925). The program is a zombie
/// then, and `kill(2)` succeeds and does nothing, so `signal` said `Ok`: a
/// test of a clean shutdown passed for a program that had quit on its own,
/// with no handler at all.
#[test]
#[cfg(unix)]
fn a_signal_to_a_program_that_already_exited_is_refused() -> termlens::Result<()> {
    let mut t = emit(&["up", "--exit", "0"])?;
    match t.wait_until(|_| false) {
        Err(Error::Eof { .. }) => {}
        other => panic!("the program exits, and the terminal closes: {other:?}"),
    }
    // The terminal closes a moment before the program is a zombie, and until
    // then a signal is rightly delivered.
    let start = Instant::now();
    let err = loop {
        match t.signal(Signal::Term) {
            Err(err) => break err,
            Ok(()) => assert!(
                start.elapsed() < Duration::from_secs(5),
                "a signal to a program that exited long ago is said to be delivered"
            ),
        }
        std::thread::yield_now();
    };
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("the program has ended: "), "{err}");
    // The refusal took nothing: the exit is still there to be waited for.
    let status = t.wait_exit()?;
    assert_eq!(status.code(), Some(0), "status: {status}");
    Ok(())
}

#[test]
fn wait_until_for_overrides_the_default_timeout_upward() -> termlens::Result<()> {
    // Builder default far below the app's readiness; only the per-call
    // override can see this through.
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_millis(200)),
        // The pause after `--wait` stands in for a slow reap, so the 200 ms
        // default on `wait_exit` fails every time rather than under load.
        &[
            "--sleep",
            "1s",
            "late-bloomer",
            "--wait",
            "--sleep",
            "300ms",
        ],
    )?;
    t.wait_until_for(|s| s.contains("late-bloomer"), Duration::from_secs(30))?;
    t.send(Key::Enter)?;
    // The exit is not under test either, and it does not always fit in the
    // 200 ms default: a loaded Windows runner took longer to reap the child
    // (stress run 35852222516, four threads).
    assert!(t.wait_exit_for(Duration::from_secs(30))?.success());
    Ok(())
}

#[test]
fn wait_until_for_overrides_the_default_timeout_downward() {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--wait"],
    )
    .unwrap();
    let start = Instant::now();
    let err = t
        .wait_until_for(|s| s.contains("never shown"), Duration::from_millis(100))
        .unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "the per-call timeout must cut the 30s default short"
    );
    match err {
        Error::Timeout { timeout, .. } => assert_eq!(timeout, Duration::from_millis(100)),
        other => panic!("expected a timeout, got: {other}"),
    }
    // Drop kills the parked child.
}

/// A signalled child has no exit code, and `code()` now says so. It used to
/// report the OS placeholder (1) alongside the true signal, so
/// `assert_eq!(status.code(), 1)` passed on a SIGTERM path — and would have
/// kept passing if the application later began exiting 1 for a real reason.
#[test]
#[cfg(unix)]
fn a_signalled_child_reports_no_exit_code() -> termlens::Result<()> {
    let mut t = emit(&["READY", "--wait"])?;
    t.wait_until(|s| s.contains("READY"))?;

    t.signal(termlens::Signal::Term)?;
    let status = t.wait_exit()?;

    assert!(!status.success(), "status: {status}");
    assert_eq!(
        status.code(),
        None,
        "a signalled child has no code: {status}"
    );
    assert!(
        status.signal().is_some(),
        "the signal is the answer: {status}"
    );
    // The Display no longer carries the invented number either.
    let shown = status.to_string();
    assert!(shown.starts_with("killed by signal"), "{shown}");
    assert!(!shown.contains("code"), "{shown}");
    Ok(())
}

/// The normal path is unchanged: a real exit code is still reported, now
/// wrapped in `Some`.
#[test]
fn a_normally_exited_child_still_reports_its_code() -> termlens::Result<()> {
    let mut t = emit(&["--exit", "7"])?;
    let status = t.wait_exit()?;
    assert_eq!(status.code(), Some(7), "status: {status}");
    assert_eq!(status.signal(), None);
    assert_eq!(status.to_string(), "exit code 7");
    Ok(())
}

/// A panic can be found on the screen with `s.contains("panicked")`, as the
/// README has promised since early on; until #311 nothing in `fixtures/` ever
/// panicked, so the claim had no test. This is the case users reach for when their
/// TUI dies in CI, and the alternate screen is the part that could have
/// eaten the message.
///
/// **Measured, not assumed**: the message survives both ways. A panic
/// raised inside the alternate screen lands in that buffer, next to what
/// the application had drawn; a panic raised after the application tore the
/// alternate screen down lands on the restored primary screen. The exit
/// status is an exit *code* of 101 — the value the Rust runtime uses — and
/// not a signal.
#[test]
fn a_panicking_child_puts_its_message_on_the_screen() -> termlens::Result<()> {
    // Wide enough that the message is one row: the runtime's own
    // `panicked at <file>:<line>` line wraps on a narrow grid, and a
    // wrapped needle is a test about the width, not about the panic.
    //
    // And every wait below names the *message*, never the word "panicked".
    // The runtime writes the location line and the message as separate
    // writes, so `contains("panicked")` is true one line before the message
    // exists — which went red on CI with the grid holding `panicked at
    // …:281:37:` and nothing under it. Waiting for the message is rule 2 of
    // "The three rules" in docs/DESIGN.md: name the last thing
    // the application paints, so that its truth implies the rest arrived.
    // "panicked" is then asserted rather than waited on — it cannot be
    // absent once the line after it is there.
    let wide = || {
        Terminal::builder()
            .size(100, 10)
            .timeout(Duration::from_secs(10))
    };

    // 1. A plain child, which is what the README's table is about.
    let mut t = common::spawn_emit(wide(), &["drew this ", "--panic", "plain panic here"])?;
    t.wait_until(|s| s.contains("plain panic here"))?;
    let s = t.screen();
    assert!(s.contains("panicked"), "the word the README promises: {s}");
    assert!(
        s.contains("plain panic here"),
        "the message reaches the grid: {s}"
    );
    assert!(s.contains("drew this"), "and what was drawn before it: {s}");
    let status = t.wait_exit()?;
    assert_eq!(
        status.code(),
        Some(101),
        "the Rust runtime's code: {status}"
    );
    assert!(!status.success(), "{status}");

    // 2. Dying inside the alternate screen, with no panic hook to leave it
    // — the shape a TUI that panics mid-draw actually has.
    let mut t = common::spawn_emit(
        wide(),
        &[
            "--csi",
            "?1049h",
            "TUI drawing here",
            "--panic",
            "boom in the alt screen",
        ],
    )?;
    t.wait_until(|s| s.contains("boom in the alt screen"))?;
    let s = t.screen();
    assert!(s.contains("panicked"), "{s}");
    assert!(s.alternate_screen(), "nothing tore it down: {s}");
    assert!(
        s.contains("TUI drawing here"),
        "the message joins the frame it died on: {s}"
    );
    assert_eq!(t.wait_exit()?.code(), Some(101));

    // 3. And after the teardown a panic hook would do, where the message
    // lands on the restored primary screen instead.
    let mut t = common::spawn_emit(
        wide(),
        &[
            "--csi",
            "?1049h",
            "TUI drawing here",
            "--csi",
            "?1049l",
            "--panic",
            "boom after teardown",
        ],
    )?;
    t.wait_until(|s| s.contains("boom after teardown"))?;
    let s = t.screen();
    assert!(s.contains("panicked"), "{s}");
    assert!(!s.alternate_screen(), "the child left it: {s}");
    assert!(
        !s.contains("TUI drawing here"),
        "what the alternate screen held went with it: {s}"
    );
    assert_eq!(t.wait_exit()?.code(), Some(101));
    Ok(())
}

/// Windows spells `PATH` as `Path`, which is how `std::env::vars_os()` gives
/// it, and ignores the case of a variable's name. The builder looked for
/// `PATH` to the letter, so one that cleared the environment and passed
/// `Path` on was refused, and told that it had removed PATH (#949).
#[cfg(windows)]
#[test]
fn a_bare_name_is_found_along_path_however_it_is_spelled() -> termlens::Result<()> {
    let (own, path) = std::env::vars_os()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
        .expect("this process has a Path");
    for name in [own, "Path".into(), "path".into(), "PATH".into()] {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .env_clear()
            .env(&name, &path)
            .args(["/c", "echo done"])
            .spawn("cmd.exe")?;
        t.wait_until(|s| s.contains("done"))?;
    }
    Ok(())
}

/// `npm` and many others are batch files on Windows, each beside a script of
/// the same name for other systems. The PTY layer tried to start that one.
///
/// `npm` is in `C:\Program Files\nodejs`, and Windows did not find such a file
/// when an argument had a blank too. It never found one in the second folder.
#[cfg(windows)]
#[test]
fn a_batch_file_is_started_by_its_name_alone() -> termlens::Result<()> {
    for name in ["termlens (x86)", "termlens-r&d,1"] {
        let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("greet"), "#!/bin/sh\necho hello $1\n")?;
        std::fs::write(
            folder.join("greet.cmd"),
            "@echo good morning, %~1 and %~2.\r\n@set /p line=\r\n@exit /b 3\r\n",
        )?;
        let greeted = |args: [&str; 2], says: &str| {
            let mut t = Terminal::builder()
                .timeout(Duration::from_secs(30))
                .env("PATH", &folder)
                .args(args)
                .spawn("greet")?;
            t.wait_until(|s| s.contains(says))?;
            t.send(Key::Enter)?;
            t.wait_exit()
        };
        for (args, says) in [
            (["dear", "you"], "good morning, dear and you."),
            (["dear reader", "you"], "good morning, dear reader and you."),
            (["dear", "all of you"], "good morning, dear and all of you."),
        ] {
            assert_eq!(greeted(args, says)?.code(), Some(3), "{args:?}");
        }
        std::fs::remove_dir_all(&folder)?;
    }
    Ok(())
}

/// A batch file gets its arguments as they were given. Windows' shell runs it,
/// and reads them first: `&`, `>`, `%` and some others mean something to it.
///
/// This one hands them on with `%*`, as `npm.cmd` and its like do. So the shell
/// reads them twice. Each text is on a row of its own, and a row more or less
/// would be something that the shell did with one.
#[cfg(windows)]
#[test]
fn a_batch_file_gets_its_arguments_as_they_are() -> termlens::Result<()> {
    let folder = std::env::temp_dir().join(format!("termlens-arguments-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let hands_on = hands_its_arguments_on(&folder)?;

    let mut texts: Vec<String> = [
        "http://localhost/?a=1&b=2",
        r#"{"name": "dear reader", "tags": ["a&b", "<c>"]}"#,
        r#"{"a":"b&c"}"#,
        r#"say "hi"#,
        "react@^18.2.0",
        "foo@>=1.2 <2 || 3",
        "--list=a,b;c",
        "50% of %PATH%",
        "%cd%%cd%",
        "%1 %* %~dp0",
        "!PATH!",
        r"C:\dir\",
        r"C:\my dir\",
        r#"\\server\"share"\"#,
        "(a) b)",
        "'~`{x}[y]$HOME#*?",
        "caf\u{e9} \u{65e5}\u{672c}",
        "",
    ]
    .map(str::to_owned)
    .into();
    let read_by_the_shell: Vec<char> = "\"%^&|<>()=,;!\\ a".chars().collect();
    for first in &read_by_the_shell {
        texts.extend(
            read_by_the_shell
                .iter()
                .map(|second| format!("{first}{second}")),
        );
    }

    // The shell takes a line of 8,191 characters at most.
    for texts in texts.chunks(50) {
        let mut args = Vec::new();
        for text in texts {
            args.extend(["--text", text, ".", "NL"]);
        }
        let mut t = Terminal::builder()
            .size(70, 60)
            .timeout(Duration::from_secs(30))
            .current_dir(&folder)
            .args(args)
            .args(["that was all", "--wait"])
            .spawn(&hands_on)?;
        let screen = t.wait_until(|s| s.contains("that was all"))?;
        for (row, text) in (0..).zip(texts) {
            assert_eq!(
                screen.row_text(row).trim_end(),
                format!("{text}."),
                "{text:?} in {screen}"
            );
        }
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    let files = std::fs::read_dir(&folder)?.count();
    assert_eq!(files, 1, "the batch file is there, and nothing else");

    // A long one too: Windows' shell takes 8,191 characters in a line, and each
    // quote in an argument is two there.
    let pairs: Vec<String> = (0..500).map(|n| format!(r#""k{n}":"v""#)).collect();
    let text = format!("{{{}}}", pairs.join(","));
    let mut t = Terminal::builder()
        .size(250, 30)
        .timeout(Duration::from_secs(30))
        .args(["--text", &text, ".", "NL", "that was all", "--wait"])
        .spawn(&hands_on)?;
    let screen = t.wait_until(|s| s.contains("that was all"))?;
    let shown: String = (0..30).map(|row| screen.row_text(row)).collect();
    assert!(shown.starts_with(&format!("{text}.")), "{screen}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let long = "a".repeat(8191);
    for (arg, why) in [
        ("two\nlines", "argument 2 has a line end in it"),
        (&long, "characters, and a batch file takes 8191"),
    ] {
        let refused = Terminal::builder()
            .args(["one", arg])
            .spawn(&hands_on)
            .expect_err("no batch file can be given this")
            .to_string();
        assert!(refused.contains(why), "{refused}");
    }
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// Windows' shell takes the longest line that termlens hands to it.
#[cfg(windows)]
#[test]
fn a_batch_file_takes_the_longest_line_that_is_let_through() -> termlens::Result<()> {
    let folder = std::env::temp_dir().join(format!("termlens-longest-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let seven = folder.join("seven.cmd");
    std::fs::write(&seven, "@exit /b 7\r\n")?;
    let start = |length: usize| Terminal::builder().arg("a".repeat(length)).spawn(&seven);
    let (length, mut t) = (7000..8192)
        .rev()
        .find_map(|length| Some((length, start(length).ok()?)))
        .expect("a length that is let through");
    let code = t.wait_exit()?.code();
    assert_eq!(code, Some(7), "an argument of {length} characters");
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// A batch file in `folder` that runs `emit` with all its arguments.
#[cfg(windows)]
fn hands_its_arguments_on(folder: &std::path::Path) -> termlens::Result<std::path::PathBuf> {
    let emit = common::fixture_bin("emit").display().to_string();
    let file = folder.join("hand on.cmd");
    std::fs::write(
        &file,
        format!("@echo off\r\nif exist \"{emit}\" (\r\n  \"{emit}\" %*\r\n)\r\n"),
    )?;
    Ok(file)
}

/// `std::fs::canonicalize` returns a path that begins with `\\?\`, which
/// Windows' shell does not know. As with `std::process::Command` it can name the
/// program and the folder all the same.
#[cfg(windows)]
#[test]
fn a_path_from_canonicalize_names_a_batch_file_and_a_folder() -> termlens::Result<()> {
    let folder = std::env::temp_dir().join(format!("termlens-whole-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    std::fs::write(
        folder.join("where.cmd"),
        "@echo off\r\necho in %cd%.\r\nset /p line=\r\n",
    )?;
    let whole = std::fs::canonicalize(&folder)?;
    let text = whole.display().to_string();
    let plain = text.strip_prefix(r"\\?\").expect("Windows gives it so");
    let emit = std::fs::canonicalize(common::fixture_bin("emit"))?;
    for (program, steps) in [
        (whole.join("where.cmd"), &[][..]),
        (emit, &["in ", "--cwd", ".", "--wait"]),
    ] {
        let mut t = Terminal::builder()
            .size(250, 10)
            .timeout(Duration::from_secs(30))
            .current_dir(&whole)
            .args(steps)
            .spawn(&program)?;
        t.wait_until(|s| s.row_text(0).trim_end() == format!("in {plain}."))?;
        t.send(Key::Enter)?;
        t.wait_exit()?;
    }
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// Ctrl+C ends the program that a batch file has started, and then Windows'
/// shell asks whether the batch file should end too, as docs/LIMITATIONS.md says.
/// It throws away what was typed before it reads the answer: of 72 answers that
/// followed at once 3 were lost, and none of 504 that came 5 ms later or more.
#[cfg(windows)]
#[test]
fn a_batch_file_asks_after_ctrl_c() -> termlens::Result<()> {
    let folder = std::env::temp_dir().join(format!("termlens-ctrl-c-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let emit = common::fixture_bin("emit");
    std::fs::write(
        folder.join("serve.cmd"),
        format!("@\"{}\" ready NL --wait\r\n", emit.display()),
    )?;
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(30))
        .spawn(folder.join("serve.cmd"))?;
    t.wait_until(|s| s.contains("ready"))?;
    t.send(Key::Ctrl('c'))?;
    // "Terminate batch job (Y/N)?", or the same in the language of this Windows.
    let asks = t.wait_until(|s| s.contains("/N)"))?.text();
    let yes = asks
        .split("/N)")
        .next()
        .and_then(|before| before.chars().last());
    let yes = yes.expect("a letter for yes");
    // A busy machine can need longer than the page says.
    for _ in 0..10 {
        let sent = t
            .send_after(Duration::from_millis(200), Key::Char(yes))
            .and_then(|()| t.send(Key::Enter));
        // An error says that it has ended since the last look.
        if sent.is_err() || t.wait_exit_for(Duration::from_secs(3)).is_ok() {
            break;
        }
    }
    t.wait_exit()?;
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// A program that reads single keys gets Ctrl+C as one of them. So Windows' shell
/// hears nothing of it behind such a program, and does not ask.
#[cfg(windows)]
#[test]
fn a_batch_file_does_not_ask_after_ctrl_c_in_raw_mode() -> termlens::Result<()> {
    let folder = std::env::temp_dir().join(format!("termlens-raw-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let form = common::fixture_bin("form-echo");
    std::fs::write(
        folder.join("form.cmd"),
        format!("@\"{}\"\r\n", form.display()),
    )?;
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(30))
        .spawn(folder.join("form.cmd"))?;
    t.wait_until(|s| s.contains("form-echo ready"))?;
    t.send(Key::Ctrl('c'))?;
    t.wait_until(|s| s.contains("last: ctrl:c"))?;
    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

/// A program for another processor is an error, whose reason says so. Windows
/// can show a box for it and wait for a click, and `spawn` waited with it. A
/// program that is started has the setting of the test process all the same.
///
/// The setting belongs to the process, so this runs itself again, and once more
/// in a terminal.
#[cfg(windows)]
#[test]
fn no_box_waits_for_a_click() -> termlens::Result<()> {
    const NAME: &str = "no_box_waits_for_a_click";
    const ROLE: &str = "TERMLENS_TEST_BOX";
    #[link(name = "kernel32")]
    extern "system" {
        fn GetErrorMode() -> u32;
        fn SetErrorMode(mode: u32) -> u32;
    }
    let again = ["--exact", NAME, "--nocapture", "--test-threads=1"];
    match std::env::var(ROLE).as_deref() {
        Ok("in the terminal") => {
            // SAFETY: a question without an argument.
            #[allow(unsafe_code)]
            let mode = unsafe { GetErrorMode() };
            println!("the program's setting is {mode}.");
            return Ok(());
        }
        Ok(_) => {
            // SAFETY: a number. 0 allows every box, as at a desk.
            #[allow(unsafe_code)]
            unsafe {
                SetErrorMode(0)
            };
        }
        Err(_) => {
            let mut boxes = common::rerun_self(&["emit"])?
                .args(again)
                .env(ROLE, "with boxes")
                .spawn()?;
            let begun = Instant::now();
            while boxes.try_wait()?.is_none() {
                if begun.elapsed() > Duration::from_secs(60) {
                    boxes.kill()?;
                    panic!("Windows shows a box, and `spawn` waits for a click");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(boxes.wait()?.success(), "it says why above");
            return Ok(());
        }
    }

    let mut program = std::fs::read(common::fixture_bin("emit"))?;
    // The header names the place of the mark, and behind it is the processor.
    let mark = u32::from_le_bytes(program[60..64].try_into().expect("four bytes")) as usize;
    // ARM64 and Itanium. This Windows knows both and runs neither.
    let other: u16 = if cfg!(target_arch = "x86_64") {
        0xAA64
    } else {
        0x0200
    };
    program[mark + 4..mark + 6].copy_from_slice(&other.to_le_bytes());
    let file = std::env::temp_dir().join(format!("termlens-other-{}.exe", std::process::id()));
    std::fs::write(&file, program)?;
    let refused = Terminal::builder().spawn(&file);
    std::fs::remove_file(&file)?;
    let reason = refused.expect_err("it is no program for here").to_string();
    for says in [
        format!("cannot execute {}: ", file.display()),
        " (os error ".to_owned(),
        "; it was built for another processor".to_owned(),
    ] {
        assert!(reason.contains(&says), "{reason}");
    }
    assert!(!reason.contains("CreateProcess"), "{reason}");

    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(30))
        .env(ROLE, "in the terminal")
        .args(again)
        .spawn(std::env::current_exe()?)?;
    t.wait_until(|s| s.contains("the program's setting is 0."))?;
    t.wait_exit()?;
    Ok(())
}

/// How long `wait_exit` waits once the program is gone depends on the
/// console (#978). Windows' own may still have to draw what the program wrote
/// last, and gets half a second. Microsoft's newer one has passed all of it
/// on by then. The fastest of five counts, as a busy machine can add to any.
#[cfg(windows)]
#[test]
fn an_exit_is_waited_for_as_long_as_the_console_needs() -> termlens::Result<()> {
    let mut fastest = Duration::MAX;
    for _ in 0..5 {
        let mut t = common::spawn_emit(
            Terminal::builder().timeout(Duration::from_secs(30)),
            &["ready", "--wait", "the last words"],
        )?;
        t.wait_until(|s| s.contains("ready"))?;
        let started = Instant::now();
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
        fastest = fastest.min(started.elapsed());
        assert!(t.screen().contains("the last words"), "{}", t.screen());
    }
    let most = Duration::from_millis(400);
    assert_eq!(fastest < most, cfg!(newer_conpty), "{fastest:?}");
    Ok(())
}

/// A pseudoconsole never reports EOF while it is open, so on Windows a
/// reaped child plus the drain grace is the terminal closing — measured from
/// the reap. Every wait used to restart the grace, so waits shorter than it
/// never saw the exit and a send to the dead child was not refused (#593).
#[cfg(windows)]
#[test]
fn short_waits_after_the_exit_see_the_terminal_close() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .args(["/c", "echo done"])
        .spawn("cmd")?;
    t.wait_until(|s| s.contains("done"))?;
    // Waits of a fifth of the grace each that Windows' own console has, for
    // four graces in all.
    for _ in 0..20 {
        match t.wait_until_for(|_| false, Duration::from_millis(100)) {
            Err(Error::Eof { .. }) => {
                assert!(
                    matches!(t.send_str("x"), Err(Error::Write { .. })),
                    "a closed terminal refuses input"
                );
                return Ok(());
            }
            Err(Error::Timeout { .. }) => {}
            other => panic!("only the exit can end this wait: {other:?}"),
        }
    }
    panic!("two seconds of short waits after the exit never saw the terminal close");
}

/// The end of the program ends a wait for quiet, whose quiet time can be
/// far longer than the rest of the test. On Windows, where nothing but the
/// exit says so, `wait_idle` and `wait_stable` slept through the whole quiet
/// time before they looked for it (#950).
#[test]
fn an_exit_ends_a_wait_for_quiet_before_the_quiet_time_is_over() -> termlens::Result<()> {
    let quiet = Duration::from_secs(20);
    for wait in ["wait_idle", "wait_stable"] {
        let mut t = common::spawn_emit(Terminal::builder(), &["done"])?;
        let started = Instant::now();
        if wait == "wait_idle" {
            t.wait_idle_for(quiet, quiet * 2)?;
        } else {
            let screen = t.wait_stable_for(quiet, quiet * 2)?;
            assert!(screen.contains("done"), "{screen}");
        }
        // The program ends at once, and with Windows' own console its output
        // gets half a second more.
        let took = started.elapsed();
        assert!(took < quiet / 2, "{wait} took {took:?}");
    }
    Ok(())
}
