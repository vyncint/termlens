//! Shared helpers for integration tests (not a test binary itself).

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use termlens::{Terminal, TerminalBuilder};

pub(crate) mod page;

/// Spawn the `emit` fixture with `steps` from a builder the caller has
/// already sized and timed: what `sh -c 'printf …; read _'` used to be,
/// with no shell deciding how `printf` reads an escape (#249). The steps
/// are documented in `fixtures/emit/src/steps.txt`, which is both the
/// fixture's module header and its `--help`; `check-emit-steps.sh` holds
/// that list against the steps the fixture implements.
///
/// This module is compiled into every test binary that declares it, and
/// not every one of them uses every helper.
#[allow(dead_code)]
pub(crate) fn spawn_emit(builder: TerminalBuilder, steps: &[&str]) -> termlens::Result<Terminal> {
    builder.args(steps).spawn(fixture_bin("emit"))
}

/// [`spawn_emit`] from the default builder.
#[allow(dead_code)]
pub(crate) fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    spawn_emit(Terminal::builder(), steps)
}

/// Write an executable script at `path` through `sh`, so that this process
/// never holds the file open for writing. A test binary forks all the time,
/// and a child forked while the file was open keeps a copy of the
/// descriptor until it execs. Running the script in that window fails with
/// ETXTBSY, "Text file busy", which is never the failure under test.
#[cfg(unix)]
#[allow(dead_code)]
pub(crate) fn write_script(path: &std::path::Path, contents: &str) {
    let status = Command::new("sh")
        .args(["-c", r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(contents)
        .status()
        .expect("sh runs");
    assert!(status.success(), "writing {} failed", path.display());
}

/// A program by a name to start it with, from [`each_way`].
#[cfg(unix)]
#[allow(dead_code)]
pub(crate) struct Program {
    pub(crate) name: PathBuf,
    /// What a name that leads through a descriptor needs for as long as it
    /// is used: the open file, and the directory with the link.
    held: Option<(std::fs::File, PathBuf)>,
}

#[cfg(unix)]
impl Drop for Program {
    fn drop(&mut self) {
        if let Some((_, dir)) = self.held.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// `program` once for each way termlens has of starting one (#1003).
///
/// On Linux with glibc that is `posix_spawn`, and the `fork` that macOS and
/// musl always take would run in no test there. But a name that leads through
/// a descriptor of this process (`/proc/self/fd/9`) is found by the second
/// alone, because the first closes the descriptors before the exec. So the
/// second name here is a link to such a one. It is a link so that the program
/// still gets its own name as its first argument.
#[cfg(unix)]
#[allow(dead_code)]
pub(crate) fn each_way(program: &std::path::Path) -> Vec<Program> {
    let mut all = vec![Program {
        name: program.to_owned(),
        held: None,
    }];
    if cfg!(target_os = "linux") {
        let file = std::fs::File::open(program).expect("the program can be read");
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("by-descriptor-{}-{fd}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory for the link");
        let name = dir.join(program.file_name().expect("a program has a name"));
        std::os::unix::fs::symlink(format!("/proc/self/fd/{fd}"), &name).expect("a link");
        all.push(Program {
            name,
            held: Some((file, dir)),
        });
    }
    all
}

/// Make the system call `number` fail with `errno` in this thread, and in
/// every thread and process that it starts from now on. That stands in for
/// what a test machine does not have: an older kernel, a program of another
/// user. Nothing takes it back, so a test calls this in a thread of its own.
///
/// `false` where the system does not allow such a filter, in some containers.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) fn refuse(number: libc::c_long, errno: libc::c_int) -> bool {
    filter(number, &[(None, errno)])
}

/// [`refuse`] for `kill`, and only for these targets, each with an errno of
/// its own. With an errno of 0 the call succeeds and does nothing.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) fn refuse_to_signal(targets: &[(libc::pid_t, libc::c_int)]) -> bool {
    let rules: Vec<_> = targets
        .iter()
        .map(|&(target, errno)| (Some(target), errno))
        .collect();
    filter(libc::SYS_kill, &rules)
}

/// Answer the system call `number` with the errno of the first rule for its
/// first argument. A rule without one is for every argument.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
fn filter(number: libc::c_long, rules: &[(Option<libc::pid_t>, libc::c_int)]) -> bool {
    let number = u32::try_from(number).expect("a system call's number");
    let step = |code: u32, jt, jf, k| libc::sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    let load = |at: usize| step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, at as u32);
    // Both look at what was loaded last, and can skip the step after them.
    let skip_if = |value| step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, 1, 0, value);
    let skip_unless = |value| step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, 0, 1, value);
    let answer = |with| step(libc::BPF_RET | libc::BPF_K, 0, 0, with);
    // An argument takes 64 bits, and a pid is in the lower half of them.
    let lower_half = if cfg!(target_endian = "big") { 4 } else { 0 };
    let mut steps = vec![
        load(std::mem::offset_of!(libc::seccomp_data, nr)),
        skip_if(number),
        answer(libc::SECCOMP_RET_ALLOW),
        load(std::mem::offset_of!(libc::seccomp_data, args) + lower_half),
    ];
    for &(target, errno) in rules {
        let errno = u32::try_from(errno).expect("an errno");
        steps.extend(target.map(|target| skip_unless(target as u32)));
        steps.push(answer(libc::SECCOMP_RET_ERRNO | errno));
    }
    steps.push(answer(libc::SECCOMP_RET_ALLOW));
    let filter = libc::sock_fprog {
        len: steps.len() as u16,
        filter: steps.as_mut_ptr(),
    };
    // SAFETY: both calls read their arguments only, and `filter` and the
    // steps it points to outlive them.
    #[allow(unsafe_code)]
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &raw const filter,
            ) == 0
    }
}

/// Build one binary or example with Cargo and return the path Cargo gives
/// for it. `target` selects it (`["-p", "termlens", "--example", "inspect"]`)
/// and `name` is the target's name.
///
/// The path is read from Cargo's own `compiler-artifact` message. It used to
/// be worked out from where this test binary sits, two directories up from
/// `target/<profile>/deps/`, and Cargo 1.100 moved test binaries to
/// `target/<profile>/build/<package>/<hash>/out/`: every test that ran a
/// binary found that way failed with `NotFound`. Where Cargo keeps a test
/// binary is its own business; where it put what it was asked to build is
/// something it reports.
///
/// The build uses this test's profile, as [`fixture_bin`] does, so a
/// `--release` test run measures a release binary.
#[allow(dead_code)]
pub(crate) fn cargo_built(target: &[&str], name: &str) -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.arg("build").args(target);
    if !cfg!(debug_assertions) {
        cmd.arg("--release");
    }
    // The messages go to stdout; the build's own progress and any compile
    // error stay on stderr, where a failing test shows them.
    let out = cmd
        .arg("--message-format=json")
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("failed to run cargo build");
    assert!(out.status.success(), "cargo build {target:?} failed");
    let stdout = String::from_utf8(out.stdout).expect("cargo's messages are UTF-8");
    built_executable(&stdout, name)
        .unwrap_or_else(|| panic!("cargo build {target:?} reported no executable named {name}"))
}

/// The executable Cargo reports for the target `name` in a
/// `--message-format=json` stream: the `executable` of its
/// `compiler-artifact` message. A library, or a target that was not built,
/// has none.
#[allow(dead_code)]
pub(crate) fn built_executable(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact" && message["target"]["name"] == name
        })
        .filter_map(|message| message["executable"].as_str().map(PathBuf::from))
        .next_back()
}

/// Fixture names already rebuilt by this test process.
static BUILT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Set on a run of this test binary that [`rerun_self`] started: the
/// process that started it has built every fixture already.
const FIXTURES_BUILT: &str = "TERMLENS_TEST_FIXTURES_BUILT";

/// A command that runs this test binary again, for a test that needs a
/// process of its own (its own environment, or a second writer of the same
/// artifact). The fixtures the run spawns are built here first, and the
/// run is told so, and builds none: its `cargo build` would relink each
/// one, removing the file before linking it again, while a test in this
/// process runs it, which then finds nothing there (#278 again, on three
/// macOS stress shards of the v0.11.9 release commit).
#[allow(dead_code)]
pub(crate) fn rerun_self(fixtures: &[&str]) -> std::io::Result<Command> {
    for name in fixtures {
        fixture_bin(name);
    }
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env(FIXTURES_BUILT, "1");
    Ok(cmd)
}

/// Path to a fixture binary (a sibling workspace member, so
/// `CARGO_BIN_EXE_*` is unavailable). Always runs `cargo build -p`
/// once per fixture per test process: `cargo test` links test
/// harnesses into `deps/` but does not refresh the plain bin artifact,
/// so an existing `target/<profile>/<name>` can be stale and would
/// silently test old fixture code. The build no-ops in milliseconds
/// when everything is fresh (and stress.yml prebuilds --all-targets). A
/// run started by [`rerun_self`] builds nothing: its parent has.
pub(crate) fn fixture_bin(name: &str) -> PathBuf {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let target_dir = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("target")
        },
        PathBuf::from,
    );
    // `.exe` on Windows, nothing elsewhere — the same rule Cargo used to
    // name the artifact this path has to find.
    let bin = target_dir
        .join(profile)
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));

    let mut built = BUILT.lock().unwrap();
    if !built.iter().any(|b| b == name) && std::env::var_os(FIXTURES_BUILT).is_none() {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut cmd = Command::new(cargo);
        cmd.args(["build", "-p", name]);
        if profile == "release" {
            cmd.arg("--release");
        }
        let status = cmd.status().expect("failed to run cargo build");
        assert!(status.success(), "cargo build -p {name} failed");
        built.push(name.to_owned());
    }
    drop(built);

    assert!(bin.exists(), "fixture binary missing at {}", bin.display());
    bin
}
