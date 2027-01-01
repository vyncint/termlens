//! Starting the child inside the PTY.
//!
//! On Unix termlens starts the child itself instead of handing the command
//! to the PTY layer's `spawn_command`. Between fork and exec, portable-pty
//! closes every descriptor above stdio, and one of them is the pipe through
//! which std reports a failed `exec`. A program that exists but cannot be
//! executed, such as a script whose `#!` interpreter is missing, then died
//! of a runtime abort, and `spawn` returned `Ok` with a child already killed
//! by SIGABRT (#563).
//!
//! The child gets what portable-pty 0.9.0 gives it: the same program
//! resolution, working directory, environment, session, signals and
//! descriptors. There are two ways to it (#1003):
//!
//! - `posix_spawn`, where the C library can do all of it: glibc since 2.34.
//!   Nothing of this process runs in the child, so no lock that another
//!   thread holds can stop it, and no memory has to be copied for it.
//! - `fork` and `execve` everywhere else, through `std::process::Command`.
//!   What runs between the two takes no memory from Rust's allocator.
//!
//! The test at the foot of this file starts one probe each way and once
//! through the PTY layer, and requires the same answers. So a portable-pty
//! release that changes its own spawn fails there rather than drifting apart
//! from this one unseen.
//!
//! Whatever neither way can take goes to the PTY layer unchanged: a bare name
//! that is not on `PATH` (the PTY layer says so, in the words termlens has
//! always reported), a slave device that cannot be named or opened, and,
//! where only the `fork` is left, a process whose children the kernel reaps
//! (std would panic reporting a failure). Windows always goes there, because
//! ConPTY reports a failed `CreateProcess` directly. But termlens finds the
//! program there too, before it opens a console ([`windows`]), and gives it the
//! variables ([`prepare`]). What a program inherits there besides, whether it
//! hears Ctrl+C, is set in `ctrl_c.rs`, and `no_box.rs` sees to it that Windows
//! returns an error instead of showing it.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use portable_pty::{Child, CommandBuilder, PtyPair};

/// A child running in the PTY, as the PTY layer hands one back.
pub(crate) type PtyChild = Box<dyn Child + Send + Sync>;

/// The variables a child never inherits, though `env` may set them. Each
/// states the terminal's size, and curses and `tput` take it over the size
/// the PTY reports, so one exported by the shell that ran the tests laid
/// the program out at that shell's size, not at the builder's, and kept it
/// there across a resize (#709). Without them the child asks the PTY.
pub(crate) const NOT_INHERITED: [&str; 2] = ["COLUMNS", "LINES"];

/// Give `cmd` its variables, and on Windows find its program, or say why there
/// is none. That is done before a terminal is opened for it.
///
/// `env` is set on top of the inherited environment less [`NOT_INHERITED`], or
/// on top of nothing when `env_clear` is set. Later entries in `env` win.
///
/// The inherited environment is that of this process. On Windows the PTY layer
/// has put the values of the registry in its place wherever there is one. So a
/// program did not see the `PATH` of the shell, or of the workflow step, that
/// ran the test, and was not looked for there either.
pub(crate) fn prepare(
    cmd: &mut CommandBuilder,
    env_clear: bool,
    env: &[(OsString, OsString)],
) -> Result<(), String> {
    if env_clear || cfg!(windows) {
        cmd.env_clear();
    }
    if !env_clear {
        #[cfg(windows)]
        for (key, value) in crate::library_folders::variables() {
            cmd.env(key, value);
        }
        for key in NOT_INHERITED {
            cmd.env_remove(key);
        }
    }
    for (key, value) in env {
        cmd.env(key, value);
    }
    #[cfg(windows)]
    {
        // A folder on PATH can be on a drive without a disk in it.
        let _no_box = crate::no_box::NoBox::for_a_start();
        windows::refuse_nul(cmd.get_argv(), env)?;
        let here = std::env::current_dir().unwrap_or_default();
        let (name, args) = cmd.get_argv().split_at(1);
        let program = windows::find(&name[0], &here, cmd.get_env("PATH"))?;
        let words = windows::words(program, args, std::env::var_os("SystemRoot").as_deref())?;
        if windows::have_a_quote(&words) {
            cmd.env(windows::QUOTE, "\"");
        }
        *cmd.get_argv_mut() = words;
        if let Some(folder) = cmd.get_cwd() {
            cmd.cwd(windows::plain(folder.into()));
        }
    }
    Ok(())
}

/// Start `cmd`, which [`prepare`] has prepared with the same `env_clear` and
/// `env`, on the slave side of `pair`.
///
/// `cmd` names the directory to run in. One that is not there is an error,
/// though the builder has looked: it can go away in between, and the PTY
/// layer runs the child in its home directory then, without a word (#935).
pub(crate) fn spawn_child(
    pair: &PtyPair,
    cmd: CommandBuilder,
    env_clear: bool,
    env: &[(OsString, OsString)],
) -> Result<PtyChild, String> {
    #[cfg(windows)]
    let _ = (env_clear, env);
    if let Some(dir) = cmd.get_cwd().map(Path::new) {
        let problem = match std::fs::metadata(dir) {
            Ok(found) if found.is_dir() => None,
            Ok(_) => Some("it is not a directory".to_owned()),
            Err(error) => Some(error.to_string()),
        };
        if let Some(problem) = problem {
            return Err(format!("cannot enter {}: {problem}", dir.display()));
        }
    }
    #[cfg(unix)]
    if let Some(spawned) = unix::spawn(pair.master.as_ref(), &cmd, env_clear, env, false) {
        return spawned;
    }
    #[cfg(windows)]
    let program = std::path::PathBuf::from(&cmd.get_argv()[0]);
    #[cfg(windows)]
    let (_heard, _no_box) = (
        crate::ctrl_c::Heard::by_what_starts_now(),
        crate::no_box::NoBox::for_a_start(),
    );
    pair.slave.spawn_command(cmd).map_err(|error| {
        let said = error.to_string();
        #[cfg(windows)]
        let said = windows::explain(&said, &program);
        said
    })
}

/// Whether a start leaves this process alone, and copies nothing of it with a
/// `fork`. Not so on macOS, with musl, and with a glibc before 2.34.
#[cfg(unix)]
pub(crate) fn starts_without_fork() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    return without_fork::usable().is_some();
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    false
}

/// Whether this process's children are reaped by the kernel the moment they
/// exit, so that no wait of ours can ever see their status.
#[cfg(unix)]
pub(crate) fn children_reaped_by_the_kernel() -> bool {
    unix::children_reaped_by_the_kernel()
}

/// Why a bare name cannot be started: no folder of `path` has such a
/// program, and `there` is the first file of that name which is none.
/// The PTY layer says so on several lines, and its first one, the only
/// one that many logs show of a failed test, gives no reason.
fn not_on_path(program: &Path, path: Option<&OsStr>, there: Option<&Path>) -> String {
    let name = program.display();
    let Some(path) = path else {
        return format!(
            "there is no PATH to look for `{name}` in — give an absolute path, or set a \
             PATH with .env(\"PATH\", …)"
        );
    };
    let there = there.map_or_else(String::new, |file| {
        let is = if file.is_dir() {
            "a directory"
        } else {
            "not executable"
        };
        format!("; {} is {is}", file.display())
    });
    // Not `{path:?}`, which doubles every `\` of a PATH on Windows.
    let path = path.to_string_lossy();
    format!("there is no program `{name}` on PATH{there} (PATH is \"{path}\")")
}

/// How a program is found on Windows, and told about if it is not.
///
/// The PTY layer looks for it too, and termlens left it to that. It put the
/// endings of `PATHEXT` in the place of whatever follows the last dot of a name,
/// so `git.exe status` ran `git.exe`, and `python3.11` could run `python3.exe`. It
/// took the first file of a name, and so the shell script `npm` that stands
/// beside `npm.cmd`. And Windows was asked to start whatever it had found.
///
/// Nothing here is a call of Windows, so its tests run everywhere.
#[cfg(any(windows, test))]
mod windows {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
    use std::path::{Component, Path, PathBuf};

    /// What a name can leave out: nothing, or the ending of a file that
    /// `CreateProcess` starts. In the order of Windows' own shell.
    const ENDINGS: [&str; 5] = ["", ".com", ".exe", ".bat", ".cmd"];

    /// The file to start for `program`, or why there is none.
    ///
    /// A name alone is looked for along `path` and nowhere else, as on Unix. A
    /// name with a folder in it is a path from `here` first, the folder of this
    /// process, and `sub/x` is looked for along `path` after that.
    pub(super) fn find(
        program: &OsStr,
        here: &Path,
        path: Option<&OsStr>,
    ) -> Result<PathBuf, String> {
        let program = Path::new(program);
        let mut parts = program.components();
        // `x` and `sub/x`, and not `./x` or a whole path.
        let can_be_on_path = matches!(parts.next(), Some(Component::Normal(_)));
        let bare = can_be_on_path && parts.next().is_none();
        let starts = |file: &PathBuf| why_not(file).is_none();
        let along_path = |fits: &dyn Fn(&PathBuf) -> bool| {
            std::env::split_paths(path.filter(|_| can_be_on_path)?)
                // Here an empty entry does not mean the folder of this process.
                .filter(|folder| !folder.as_os_str().is_empty())
                .flat_map(|folder| spelled_out(&folder.join(program)))
                .find(|file| fits(file))
        };
        let file = here.join(program);
        let mut found = None;
        if !bare {
            found = spelled_out(&file).into_iter().find(starts);
        }
        if let Some(file) = found.or_else(|| along_path(&starts)) {
            // The PTY layer looks for what it is given, and takes a whole path.
            return Ok(plain(std::path::absolute(&file).unwrap_or(file)));
        }
        if bare {
            let there = along_path(&|file| file.exists());
            return Err(super::not_on_path(program, path, there.as_deref()));
        }
        // The one that is there has the reason.
        let there = spelled_out(&file).into_iter().find(|file| file.exists());
        let file = there.unwrap_or(file);
        let reason = why_not(&file).unwrap_or_else(|| "it was not there a moment ago".to_owned());
        Err(format!("cannot execute {}: {reason}", file.display()))
    }

    /// `path` without the `\\?\` that `std::fs::canonicalize` puts before it, where
    /// it means the same without.
    ///
    /// Windows' shell knows no such path. It does not find a batch file by it, and
    /// does not run in such a folder, but in the one of Windows. Nor do many other
    /// programs. `std::process::Command` takes it away too.
    pub(super) fn plain(path: PathBuf) -> PathBuf {
        let shorter = path.to_str().and_then(|path| {
            let rest = path.strip_prefix(r"\\?\")?;
            match rest.strip_prefix(r"UNC\") {
                Some(share) => Some(format!(r"\\{share}")),
                None => (rest.get(1..3) == Some(r":\")).then(|| rest.to_owned()),
            }
        });
        // Some names, such as `a.`, and those that are long need it.
        let same = |plain: &String| {
            plain.len() < 260
                && std::path::absolute(plain).is_ok_and(|whole| whole.as_os_str() == plain.as_str())
        };
        shorter.filter(same).map_or(path, PathBuf::from)
    }

    /// The files that `file` can mean.
    fn spelled_out(file: &Path) -> [PathBuf; 5] {
        ENDINGS.map(|ending| {
            let mut name = file.as_os_str().to_owned();
            name.push(ending);
            name.into()
        })
    }

    /// Why Windows would not start `file`, as far as that can be seen.
    ///
    /// Windows is not asked about a file that is no program. It takes one that is
    /// called `.exe` or `.com` for a program of 16 bits, and makes a note of that
    /// for its statistics. When two threads of a process are there at once, that
    /// can end the process without a word (0xc0000409, in `Upload16BitUTCData` of
    /// kernel32).
    ///
    /// What cannot be read is left to Windows. That is so for the files which its
    /// Store puts on `PATH`, for Python and others: only `CreateProcess` can open
    /// those.
    fn why_not(file: &Path) -> Option<String> {
        // In the same words on every system.
        let said = |error: io::Error| match error.kind() {
            ErrorKind::NotFound => "No such file or directory".to_owned(),
            _ => error.to_string(),
        };
        if let Err(error) = file.symlink_metadata() {
            return Some(said(error));
        }
        if file.is_dir() {
            return Some("it is a directory".to_owned());
        }
        if is_batch(file) {
            return None;
        }
        match processor(file) {
            Ok(Some(_)) => None,
            // Of what a link leads to, and not of the link.
            Ok(None) if file.metadata().is_ok_and(|found| found.len() == 0) => {
                Some("the file is empty".to_owned())
            }
            Ok(None) => Some("Windows cannot start this kind of file".to_owned()),
            // A link that leads nowhere.
            Err(error) if error.kind() == ErrorKind::NotFound => Some(said(error)),
            Err(_) => None,
        }
    }

    fn is_batch(file: &Path) -> bool {
        file.extension().is_some_and(|ending| {
            ending.eq_ignore_ascii_case("bat") || ending.eq_ignore_ascii_case("cmd")
        })
    }

    /// The words of a command line that start `file` with `args`.
    ///
    /// Windows' shell runs a batch file, and reads the line first. Each word is
    /// written for it as [`for_the_shell`] says, and arrives as it was given.
    ///
    /// `CreateProcess` calls the shell itself for such a file, and then that takes
    /// the first and the last quote of the line away. So `npm` in `C:\Program
    /// Files\nodejs` was not found once an argument had a blank too. It does not do
    /// that behind an `@`, which changes nothing else. The options are those of
    /// `std::process::Command`.
    ///
    /// `windows` is the folder of the system.
    pub(super) fn words(
        file: PathBuf,
        args: &[OsString],
        windows: Option<&OsStr>,
    ) -> Result<Vec<OsString>, String> {
        if !is_batch(&file) {
            return Ok([file.into()]
                .into_iter()
                .chain(args.iter().cloned())
                .collect());
        }
        let cannot = |why: &str| format!("cannot execute {}: {why}", file.display());
        let name =
            for_the_shell(file.as_os_str()).map_err(|why| cannot(&format!("its name {why}")))?;
        let windows = Path::new(windows.unwrap_or(r"C:\Windows".as_ref()));
        let mut words = vec![windows.join("System32").join("cmd.exe").into()];
        words.extend(["/e:ON", "/v:OFF", "/d", "/c", "@"].map(OsString::from));
        words.push(name);
        for (i, arg) in args.iter().enumerate() {
            words.push(for_the_shell(arg).map_err(|why| {
                let number = i + 1;
                cannot(&format!(
                    "argument {number} {why}, and a batch file takes none like that"
                ))
            })?);
        }
        Ok(words)
    }

    /// The name of a variable whose value is a quote. A name that begins with `=` is
    /// one for Windows itself: the shell knows it, and `set` and most programs leave
    /// it out.
    pub(super) const QUOTE: &str = "=quote";

    /// Whether the shell needs [`QUOTE`] for these words.
    pub(super) fn have_a_quote(words: &[OsString]) -> bool {
        let quote = format!("%{QUOTE}%");
        words
            .iter()
            .any(|word| word.to_string_lossy().contains(&quote))
    }

    /// `text` as a word that arrives unchanged, in a batch file and in the program
    /// that one passes it on to. Or why there is none.
    ///
    /// Outside of quotes the shell reads `&`, `>` and others for itself, and `%` it
    /// reads everywhere. So this writes what `std::process::Command` writes:
    ///
    /// - quotes around a word, unless each of its characters is harmless;
    /// - two quotes for one inside, where the program reads one and the shell still
    ///   sees a word in quotes;
    /// - behind a `%` an empty piece of `%cd%`, which is always there. So no name of
    ///   a variable stands between two of them.
    ///
    /// But the PTY layer writes the line. It puts quotes only around a word with a
    /// blank in it, and a `\` before one inside, where the text in quotes then ends
    /// for the shell. So this leaves it no quote to see: each one comes out of a
    /// variable, [`QUOTE`]. The shell puts the values in first, and looks for quotes
    /// after that.
    fn for_the_shell(text: &OsStr) -> Result<OsString, &'static str> {
        let Some(text) = text.to_str() else {
            return Err("is not valid Unicode");
        };
        if text.contains(['\r', '\n']) {
            return Err("has a line end in it");
        }
        let harmless = |c: char| c.is_alphanumeric() || r"#$*+-./:?@\_".contains(c);
        if text.is_empty() || (text.chars().all(harmless) && !text.ends_with('\\')) {
            return Ok(text.into());
        }
        let quote = format!("%{QUOTE}%");
        let blank = text.contains([' ', '\t', '\x0b']);
        let around = if blank { "" } else { &quote };
        let mut word = around.to_owned();
        // Before a quote the program reads two `\` as one.
        let mut slashes = 0;
        for c in text.chars() {
            match c {
                '"' => word.extend(["\\".repeat(slashes), quote.repeat(2)]),
                '%' => word.push_str("%%cd:~,%"),
                _ => word.push(c),
            }
            slashes = if c == '\\' { slashes + 1 } else { 0 };
        }
        if !blank {
            word.push_str(&"\\".repeat(slashes));
        }
        word.push_str(around);
        Ok(word.into())
    }

    /// An error for a zero byte, which would end an argument, a variable or, behind
    /// another one, all of the variables. In the words of the other systems.
    pub(super) fn refuse_nul(
        args: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Result<(), String> {
        let has_one = |text: &OsString| text.as_encoded_bytes().contains(&0);
        if args.iter().any(has_one) {
            return Err("nul byte found in an argument".to_owned());
        }
        match env
            .iter()
            .find(|(name, value)| has_one(name) || has_one(value))
        {
            Some((name, _)) => Err(format!(
                "nul byte found in the variable {}",
                name.to_string_lossy().replace('\0', r"\0")
            )),
            None => Ok(()),
        }
    }

    /// The processor that a program is built for, as its header has it, and `None`
    /// for a file that is no program. A program begins with `MZ`, and has `PE` at
    /// the place that the header names. One for DOS has only the first.
    fn processor(file: &Path) -> io::Result<Option<u16>> {
        let mut file = File::open(file)?;
        let (mut head, mut mark) = ([0; 64], [0; 6]);
        let read = file.read_exact(&mut head).and_then(|()| {
            let at = u32::from_le_bytes([head[60], head[61], head[62], head[63]]);
            file.seek(SeekFrom::Start(at.into()))?;
            file.read_exact(&mut mark)
        });
        match read {
            Ok(()) if head.starts_with(b"MZ") && mark.starts_with(b"PE\0\0") => {
                Ok(Some(u16::from_le_bytes([mark[4], mark[5]])))
            }
            Err(error) if error.kind() != ErrorKind::UnexpectedEof => Err(error),
            _ => Ok(None),
        }
    }

    /// The processor of this process, in the numbers of that header.
    const HERE: u16 = if cfg!(target_arch = "aarch64") {
        0xAA64
    } else {
        0x8664
    };

    /// What Windows says of a program that it has refused, in the form of every
    /// other reason. The PTY layer says before it which call failed, with the
    /// command and the folder as a programmer would write them.
    pub(super) fn explain(said: &str, program: &Path) -> String {
        let Some((_, reason)) = said.rsplit_once(" failed: ") else {
            return said.to_owned();
        };
        // Windows says "This version of %1 is not compatible with the version of
        // Windows you're running", and nobody fills the `%1`. Only Windows knows
        // whether it can run a program for another processor, so it was asked. It
        // runs those of 32 bits too, and can refuse one for any other reason.
        let of_this_kind = ["(os error 193)", "(os error 216)"]
            .iter()
            .any(|error| reason.ends_with(error));
        let other = of_this_kind && matches!(processor(program), Ok(Some(its)) if its != HERE);
        let hint = if other {
            "; it was built for another processor"
        } else {
            ""
        };
        format!("cannot execute {}: {reason}{hint}", program.display())
    }

    #[cfg(test)]
    mod tests {
        use std::ffi::OsString;
        use std::path::{Path, PathBuf};

        use super::{explain, find, have_a_quote, refuse_nul, words, HERE};

        /// A folder with these files in it, until it is dropped.
        struct Folder(PathBuf);

        /// What [`Folder::with`] writes as a program: no more than its marks.
        const PROGRAM: &str = "a program";

        /// The beginning of a program, with this mark where its header says.
        fn marked(mark: &[u8]) -> Vec<u8> {
            let mut file = b"MZ".to_vec();
            file.resize(60, 0);
            file.extend(80_u32.to_le_bytes());
            file.resize(80, 0);
            file.extend(mark);
            file
        }

        /// A program for this processor.
        fn program(processor: u16) -> Vec<u8> {
            marked(&[&b"PE\0\0"[..], &processor.to_le_bytes()].concat())
        }

        impl Folder {
            fn with(name: &str, files: &[(&str, &str)]) -> Self {
                let name = format!("termlens-find-{name}-{}", std::process::id());
                let folder = std::env::temp_dir().join(name);
                let _ = std::fs::remove_dir_all(&folder);
                for (file, text) in files {
                    let file = folder.join(file);
                    std::fs::create_dir_all(file.parent().expect("it is in the folder"))
                        .expect("a folder");
                    let bytes = match *text {
                        PROGRAM => program(HERE),
                        text => text.as_bytes().to_vec(),
                    };
                    std::fs::write(file, bytes).expect("a file");
                }
                Self(folder)
            }
        }

        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn path(folders: &[&Path]) -> OsString {
            std::env::join_paths(folders).expect("a PATH")
        }

        /// The first folder has a file of that name that is no program, as Node
        /// has one for other systems beside `npm.cmd`.
        #[test]
        fn a_name_alone_is_looked_for_on_path() {
            let first = Folder::with(
                "first",
                &[
                    ("npm", "#!/bin/sh\n"),
                    ("npm.cmd", "@echo off\n"),
                    ("git.exe", PROGRAM),
                    ("python3.exe", PROGRAM),
                    ("notes", "no program"),
                ],
            );
            let second = Folder::with(
                "second",
                &[
                    ("npm.exe", PROGRAM),
                    ("tool.com", PROGRAM),
                    ("tool.exe", PROGRAM),
                    ("make.exe", PROGRAM),
                    ("make.bat", ""),
                ],
            );
            let here = Folder::with("here", &[("only-here.exe", PROGRAM)]);
            let along = path(&[Path::new(""), &first.0, &second.0]);
            let find = |name: &str| find(name.as_ref(), &here.0, Some(&along));

            assert_eq!(find("npm"), Ok(first.0.join("npm.cmd")));
            assert_eq!(find("git"), Ok(first.0.join("git.exe")));
            assert_eq!(find("git.exe"), Ok(first.0.join("git.exe")));
            assert_eq!(find("tool"), Ok(second.0.join("tool.com")));
            assert_eq!(find("make"), Ok(second.0.join("make.exe")));

            // The PTY layer ran `git.exe` and `python3.exe` for two of these, and
            // Windows the one in the current folder.
            for name in ["git.exe status", "python3.11", "only-here.exe"] {
                let none = find(name).unwrap_err();
                let says = format!("there is no program `{name}` on PATH (PATH is ");
                assert!(none.starts_with(&says), "{none}");
            }
            let notes = find("notes").unwrap_err();
            let says = format!("; {} is not executable", first.0.join("notes").display());
            assert!(notes.contains(&says), "{notes}");
            // An empty entry does not mean the folder of this process, which has
            // such a file.
            let here = find("Cargo.toml").unwrap_err();
            assert!(!here.contains("executable"), "{here}");
        }

        #[test]
        fn a_path_names_the_file_and_may_leave_its_ending_out() {
            let files = [
                ("sub/app.exe", PROGRAM),
                ("run.BAT", ""),
                ("app.v2.exe", PROGRAM),
            ];
            let here = Folder::with("a-path-here", &files);
            let there = Folder::with("a-path-there", &files);
            let (nowhere, other) = (Path::new("nowhere"), path(&[&there.0]));
            let (app, other_app) = (here.0.join("sub/app.exe"), there.0.join("sub/app.exe"));
            // The same file wherever the process is.
            for file in ["sub/app", "sub/app.exe"] {
                assert_eq!(
                    find(here.0.join(file).as_ref(), nowhere, None),
                    Ok(app.clone())
                );
            }
            for (file, is) in [("app.v2", "app.v2.exe"), ("run.BAT", "run.BAT")] {
                let found = find(here.0.join(file).as_ref(), nowhere, None);
                assert_eq!(found, Ok(here.0.join(is)));
            }

            // From the folder of the process, then along PATH, and not with a dot.
            for file in ["sub/app", "./sub/app"] {
                assert_eq!(find(file.as_ref(), &here.0, Some(&other)), Ok(app.clone()));
            }
            assert_eq!(
                find("sub/app".as_ref(), nowhere, Some(&other)),
                Ok(other_app)
            );
            let none = find("./sub/app".as_ref(), nowhere, Some(&other)).unwrap_err();
            assert!(none.starts_with("cannot execute nowhere"), "{none}");
            assert!(none.ends_with("app: No such file or directory"), "{none}");
        }

        /// What can be seen before a console is opened for it.
        #[test]
        fn a_file_that_is_no_program_is_told() {
            let folder = Folder::with(
                "none",
                &[
                    ("tool.py", "#!/usr/bin/env python3\n"),
                    ("empty.exe", ""),
                    ("short.exe", "MZ"),
                ],
            );
            // For DOS, for the Windows before 95, and a header that leads
            // past the end.
            for (file, mark) in [("dos.exe", &b""[..]), ("old.exe", b"NE\0\0\x64\x86")] {
                std::fs::write(folder.0.join(file), marked(mark)).expect("a file");
            }
            let mut bytes = program(HERE);
            bytes[0] = b'Z';
            std::fs::write(folder.0.join("other.exe"), bytes).expect("a file");
            let other = "Windows cannot start this kind of file";
            for (file, says) in [
                ("", "it is a directory"),
                ("tool.py", other),
                ("short.exe", other),
                ("dos.exe", other),
                ("old.exe", other),
                ("other.exe", other),
                ("empty.exe", "the file is empty"),
                // The file that is there is the one told about.
                ("empty", "the file is empty"),
                ("gone", "No such file or directory"),
            ] {
                let file = folder.0.join(file);
                let none = find(file.as_os_str(), Path::new("nowhere"), None).unwrap_err();
                assert!(none.starts_with("cannot execute "), "{none}");
                assert!(none.ends_with(says), "{none}");
            }
        }

        /// A batch file behind the words of the shell, and a program alone.
        #[test]
        fn the_shell_runs_a_batch_file() {
            let start = |file: &str, args: &[&str], windows: Option<&str>| {
                let args: Vec<OsString> = args.iter().map(OsString::from).collect();
                let words = words(file.into(), &args, windows.map(str::as_ref))?;
                let word = |word: OsString| word.into_string().expect("it was text");
                Ok::<Vec<String>, String>(words.into_iter().map(word).collect())
            };
            // Nobody but the program reads these.
            let all = ["a b", "a&b", "\"", "%PATH%", "two\nlines"];
            let program = start("r&d/tool.exe", &all, Some("system")).unwrap();
            assert_eq!(program[0], "r&d/tool.exe");
            assert_eq!(program[1..], all);

            let words = start("nodejs/NPM.CMD", &["run", "dear reader"], Some("system")).unwrap();
            assert!(
                Path::new(&words[0]).ends_with("System32/cmd.exe"),
                "{words:?}"
            );
            assert_eq!(words[1..6], ["/e:ON", "/v:OFF", "/d", "/c", "@"]);
            assert_eq!(words[6..], ["nodejs/NPM.CMD", "run", "dear reader"]);
            // Where Windows is, nobody has said.
            let words = start("go.bat", &[], None).unwrap();
            assert!(words[0].starts_with(r"C:\Windows"), "{words:?}");

            // `q` is the quote.
            for (given, word) in [
                ("", ""),
                (r"--no-color", r"--no-color"),
                (r"C:\dir\a.txt", r"C:\dir\a.txt"),
                ("--name=x", "q--name=xq"),
                ("http://x/?a=1&b=2", "qhttp://x/?a=1&b=2q"),
                ("^1.2 || >2", "^1.2 || >2"),
                ("100%", "q100%%cd:~,%q"),
                ("%PATH% x", "%%cd:~,%PATH%%cd:~,% x"),
                (r#"{"a": 1}"#, "{qqaqq: 1}"),
                (r#"{"a":1}"#, "q{qqaqq:1}q"),
                // Two `\` before a quote are one. The PTY layer does it for the last.
                (r"C:\dir\", r"qC:\dir\\q"),
                (r"C:\my dir\", r"C:\my dir\"),
                (r#"\" \\""#, r"\\qq \\\\qq"),
                ("caf\u{e9}", "caf\u{e9}"),
                ("x\u{a0}y", "qx\u{a0}yq"),
            ] {
                let word = word.replace('q', "%=quote%");
                let words = start("go.bat", &["first", given], None).unwrap();
                assert_eq!(words[6..], ["go.bat", "first", &word], "{given:?}");
            }
            for name in ["r&d,(1=100%)/go.bat", "my %NAME%/go.bat"] {
                let words = start(name, &[], None).unwrap();
                let argument = start("go.bat", &[name], None).unwrap();
                assert_eq!(words[6], argument[7], "a name is a word like any other");
            }
            for end in ["\n", "a\r\nb"] {
                let refused = start("go.bat", &["a", end], None).unwrap_err();
                assert_eq!(
                    refused,
                    "cannot execute go.bat: argument 2 has a line end in it, and a batch file \
                     takes none like that"
                );
            }
        }

        /// The variable is there for those words that need it.
        #[test]
        fn a_program_gets_no_variable_that_it_does_not_need() {
            let needs = |args: &[&str]| {
                let args: Vec<OsString> = args.iter().map(OsString::from).collect();
                have_a_quote(&words("go.bat".into(), &args, None).unwrap())
            };
            assert!(!needs(&[
                "run",
                "greet",
                "--",
                "dear reader",
                r"C:\a.txt",
                "1 & 2"
            ]));
            assert!(needs(&["run", "a&b"]) && needs(&["say \"hi\""]));
        }

        #[test]
        fn a_zero_byte_is_refused() {
            let refused = |args: &[&str], env: &[(&str, &str)]| {
                let args: Vec<OsString> = args.iter().map(OsString::from).collect();
                let env: Vec<_> = env.iter().map(|(a, b)| (a.into(), b.into())).collect();
                refuse_nul(&args, &env)
            };
            assert_eq!(
                refused(&["a", ""], &[("KEY", "value"), ("EMPTY", "")]),
                Ok(())
            );
            let argument = refused(&["a", "b\0"], &[]).unwrap_err();
            assert_eq!(argument, "nul byte found in an argument");
            for (name, value, says) in [("KEY", "\0", "KEY"), ("K\0Y", "", r"K\0Y")] {
                let variable = refused(&[], &[("OTHER", ""), (name, value)]).unwrap_err();
                assert_eq!(variable, format!("nul byte found in the variable {says}"));
            }
        }

        /// The words of the PTY layer, as it writes them.
        #[test]
        fn what_windows_says_of_a_program_comes_in_the_form_of_the_others() {
            let said = r#"CreateProcessW `"\"C:\\x\\app.exe\" --out failed: 1\0"` in cwd `Some("C:\\x\0")` failed: Access is denied. (os error 5)"#;
            assert_eq!(
                explain(said, Path::new("app.exe")),
                "cannot execute app.exe: Access is denied. (os error 5)"
            );
            let other = "invalid encoding for command line argument";
            assert_eq!(explain(other, Path::new("app.exe")), other);

            let folder = Folder::with("explain", &[("here.exe", PROGRAM)]);
            let (here, there) = (folder.0.join("here.exe"), folder.0.join("there.exe"));
            std::fs::write(&there, program(0x5064)).expect("a file");
            // A program of 32 bits can be refused for a reason that any other has.
            assert!(!explain(said, &there).contains("processor"));
            for number in ["(os error 193)", "(os error 216)"] {
                let said = said.replace("(os error 5)", number);
                assert!(!explain(&said, &here).contains("processor"));
                let hint = "; it was built for another processor";
                assert!(explain(&said, &there).ends_with(hint), "{number}");
            }
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString, NulError, OsStr, OsString};
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Component, Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::AtomicPtr;

    use portable_pty::{CommandBuilder, MasterPty};

    use super::PtyChild;

    /// The signals that go back to their defaults in the child, which a test
    /// runner tends to change. Without this the child inherits an ignored
    /// SIGINT from whatever started the test. SIGPIPE is ignored in every
    /// Rust program.
    pub(super) const DEFAULT_SIGNALS: [libc::c_int; 7] = [
        libc::SIGCHLD,
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        libc::SIGALRM,
        libc::SIGPIPE,
    ];

    /// What reads a script that has no `#!` line.
    const SHELL: &str = "/bin/sh";

    /// What it takes to start a child, in the form the system takes it. All
    /// of it is made before there is a child, because a forked one may not
    /// take memory: see [`with_fork`].
    pub(super) struct Start {
        pub(super) file: CString,
        pub(super) argv: List,
        pub(super) envp: List,
        pub(super) dir: CString,
    }

    impl Start {
        /// An error when a string holds a NUL byte, which none of these can.
        pub(super) fn new(
            file: &Path,
            argv: &[&OsStr],
            env: &BTreeMap<OsString, OsString>,
            dir: &Path,
        ) -> Result<Self, NulError> {
            let text = |s: &OsStr| CString::new(s.as_bytes());
            let argv = argv
                .iter()
                .map(|word| text(word))
                .collect::<Result<_, _>>()?;
            let envp = env
                .iter()
                .map(|(key, value)| CString::new([key.as_bytes(), b"=", value.as_bytes()].concat()))
                .collect::<Result<_, _>>()?;
            Ok(Self {
                file: text(file.as_os_str())?,
                argv: List::new(argv),
                envp: List::new(envp),
                dir: text(dir.as_os_str())?,
            })
        }
    }

    /// Strings as `execve` takes them: a pointer to each one, and a null
    /// pointer at the end.
    pub(super) struct List {
        /// What the pointers lead to, kept alive.
        _strings: Vec<CString>,
        /// Atomic for one reason only: `pre_exec` wants a closure that can be
        /// shared between threads, and a plain pointer forbids that. The two
        /// have the same size and layout.
        pointers: Vec<AtomicPtr<libc::c_char>>,
    }

    impl List {
        fn new(strings: Vec<CString>) -> Self {
            let pointers = strings
                .iter()
                .map(|s| s.as_ptr().cast_mut())
                .chain([std::ptr::null_mut()])
                .map(AtomicPtr::new)
                .collect();
            Self {
                _strings: strings,
                pointers,
            }
        }

        pub(super) fn as_ptr(&self) -> *const *mut libc::c_char {
            self.pointers.as_ptr().cast()
        }
    }

    /// Start `cmd` the way the PTY layer would, or `None` to leave it to the
    /// PTY layer. `fork` is for the tests: it leaves `posix_spawn` out, which
    /// hides the other way wherever it works.
    pub(super) fn spawn(
        master: &dyn MasterPty,
        cmd: &CommandBuilder,
        env_clear: bool,
        env: &[(OsString, OsString)],
        fork: bool,
    ) -> Option<Result<PtyChild, String>> {
        let argv: Vec<&OsStr> = cmd.get_argv().iter().map(OsString::as_os_str).collect();
        let program = argv.first()?;
        let dir = Path::new(cmd.get_cwd()?);
        let file = match resolve(program, dir, cmd.get_env("PATH")) {
            Ok(file) => file,
            Err(reason) => return Some(Err(reason)),
        };
        // A handle on the slave, by name, because the PTY layer does not
        // expose its own. It is opened here first also where the child opens
        // its own, so that one that cannot be opened is still the PTY
        // layer's case. O_NOCTTY keeps the device from becoming this
        // process's controlling terminal; std adds O_CLOEXEC.
        let tty = master.tty_name()?;
        let slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(&tty)
            .ok()?;
        let env = variables(cmd, env_clear, env);
        let start = |file: &Path, argv: &[&OsStr]| Start::new(file, argv, &env, dir);
        // A script without a `#!` line is nothing the kernel can execute.
        // `execvp` hands such a file to the shell, as every shell does, and
        // neither `posix_spawn` nor `execve` does that by itself. `execvp`
        // does it with a binary too, one built for another processor for
        // example, and with an empty file, which then ran and exited with 0
        // (#1002).
        let shell = || {
            let argv: Vec<&OsStr> = [OsStr::new(SHELL), file.as_os_str()]
                .into_iter()
                .chain(argv[1..].iter().copied())
                .collect();
            is_for_the_shell(&file)
                .then(|| start(Path::new(SHELL), &argv))
                .transpose()
        };
        let started = match start(&file, &argv).and_then(|program| Ok((program, shell()?))) {
            Ok((program, shell)) => run(program, shell, &file, &tty, &slave, fork)?,
            Err(nul) => Err(io::Error::new(io::ErrorKind::InvalidInput, nul)),
        };
        Some(started.map_err(|error| explain(&error, &file, dir)))
    }

    /// Start `program` on the slave, which is called `tty`, whichever way this
    /// system has, or `None` where that is left to the PTY layer. `shell` is
    /// what to start instead once the kernel says that it does not execute
    /// such a file. The kernel is always asked first: Linux can be told of
    /// other kinds of programs. Where the shell cannot be started either, the
    /// error is the one of the file.
    fn run(
        program: Start,
        shell: Option<Start>,
        file: &Path,
        tty: &Path,
        slave: &File,
        fork: bool,
    ) -> Option<io::Result<PtyChild>> {
        let reaped_by_the_kernel = children_reaped_by_the_kernel();
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        if !fork {
            let started = match (super::without_fork::spawn(&program, tty), &shell) {
                (Some(Err(error)), Some(shell)) if error.raw_os_error() == Some(libc::ENOEXEC) => {
                    Some(super::without_fork::spawn(shell, tty)?.map_err(|_| error))
                }
                (started, _) => started,
            };
            match started {
                Some(Ok(child)) => return Some(Ok(Box::new(child))),
                // What the system says is the answer, but for a file that is
                // there and was not found. It may be named by a descriptor
                // (`/proc/self/fd/9`), and that way closes them before the
                // exec. The one below only marks them.
                Some(Err(error))
                    if reaped_by_the_kernel
                        || error.raw_os_error() != Some(libc::ENOENT)
                        || !file.is_file() =>
                {
                    return Some(Err(error));
                }
                Some(Err(_)) | None => {}
            }
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        let _ = (file, tty, fork);
        // std reports a failed exec only after reaping the child, and panics
        // when the reap fails, which it does wherever the kernel reaps
        // children itself. The PTY layer never reports the failure, so it
        // never gets that far.
        if reaped_by_the_kernel {
            return None;
        }
        Some(with_fork(program, shell, slave).map(|child| Box::new(child) as PtyChild))
    }

    /// The variables of the child: the inherited ones less those never
    /// inherited, or none, and `env` on top, whose later entries win.
    fn variables(
        cmd: &CommandBuilder,
        env_clear: bool,
        env: &[(OsString, OsString)],
    ) -> BTreeMap<OsString, OsString> {
        let mut all = BTreeMap::new();
        if !env_clear {
            all.extend(std::env::vars_os());
            for key in super::NOT_INHERITED {
                all.remove(OsStr::new(key));
            }
        }
        // When the test process has no SHELL, the PTY layer fills one in
        // from the login shell, and the builder holds the value it chose.
        if let Some(shell) = cmd.get_env("SHELL") {
            all.insert("SHELL".into(), shell.to_owned());
        }
        all.extend(env.iter().cloned());
        all
    }

    /// Start the child with `fork` and `execve`, where the C library cannot
    /// do all of it in one call.
    ///
    /// The same child tries the shell after the program. A second one would
    /// find a dead terminal: it was the first one's, and macOS and the BSDs
    /// close it, for everybody who has it open, as soon as that one exits.
    fn with_fork(
        program: Start,
        shell: Option<Start>,
        slave: &File,
    ) -> io::Result<std::process::Child> {
        let path = |s: &CStr| OsStr::from_bytes(s.to_bytes()).to_owned();
        let mut command = Command::new(path(&program.file));
        command
            .current_dir(path(&program.dir))
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave.try_clone()?);
        // SAFETY: the closure runs in the forked child, where a lock that
        // another thread held at the `fork` stays held for ever. So it takes
        // no memory, whose allocator may have such a lock: the strings and
        // lists were made before, and the `Start`s keep them alive in here. It
        // calls signal, sigemptyset, sigprocmask, setsid, ioctl and execve,
        // which are async-signal-safe and act on the child alone, and
        // `mark_close_on_exec`, which answers for itself. An error is a
        // plain errno, and std sends it to the parent without more.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(move || {
                // The PTY layer's own pre_exec step by step, but for two: the
                // umask step, which acts only on a umask termlens never sets,
                // is left out, and descriptors are marked rather than closed.
                for signal in DEFAULT_SIGNALS {
                    libc::signal(signal, libc::SIG_DFL);
                }
                let mut none = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
                libc::sigemptyset(none.as_mut_ptr());
                libc::sigprocmask(libc::SIG_SETMASK, none.as_ptr(), std::ptr::null_mut());
                // A session of its own with the PTY as its controlling
                // terminal, which is what turns ^C into SIGINT and a closed
                // master into SIGHUP.
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                mark_close_on_exec();
                // Not left to std, whose `execvp` hands whatever the kernel
                // does not know to the shell. Each returns only if it failed.
                let exec = |start: &Start| {
                    libc::execve(
                        start.file.as_ptr(),
                        start.argv.as_ptr().cast(),
                        start.envp.as_ptr().cast(),
                    );
                    io::Error::last_os_error()
                };
                let error = exec(&program);
                if let (Some(libc::ENOEXEC), Some(shell)) = (error.raw_os_error(), &shell) {
                    exec(shell);
                }
                Err(error)
            });
        }
        command.spawn()
    }

    /// Mark every descriptor above stdio close-on-exec, in the forked child.
    /// A successful exec closes the set the PTY layer closes there, and a
    /// failed one still has std's pipe to report through.
    fn mark_close_on_exec() {
        #[cfg(target_os = "linux")]
        {
            // One system call since Linux 5.11.
            // SAFETY: close_range takes its arguments by value, and sets a
            // flag on this process's descriptors.
            #[allow(unsafe_code)]
            let marked = unsafe {
                libc::syscall(
                    libc::SYS_close_range,
                    3 as libc::c_uint,
                    libc::c_uint::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                )
            };
            if marked == 0 {
                return;
            }
        }
        // SAFETY: the directory is used only when it was opened, and until it
        // is closed. An entry stays valid until the next one is read, and its
        // name ends in a NUL. opendir takes memory, from the C library and
        // not from Rust's allocator. That is allowed in a forked child: each
        // C library puts its own locks in order there (glibc, macOS, illumos,
        // and musl since 1.2.2).
        #[allow(unsafe_code)]
        unsafe {
            let listing = libc::opendir(c"/dev/fd".as_ptr());
            if listing.is_null() {
                return;
            }
            loop {
                let entry = libc::readdir(listing);
                if entry.is_null() {
                    break;
                }
                let name = CStr::from_ptr(std::ptr::addr_of!((*entry).d_name).cast());
                let fd = name.to_str().ok().and_then(|name| name.parse().ok());
                if let Some(fd) = fd.filter(|&fd: &libc::c_int| fd > 2) {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            libc::closedir(listing);
        }
    }

    /// Whether this process's children are reaped by the kernel the moment
    /// they exit: SIGCHLD ignored, or `SA_NOCLDWAIT` set on it, either
    /// inherited from whatever started the test.
    pub(super) fn children_reaped_by_the_kernel() -> bool {
        // SAFETY: with a null new action, sigaction only writes the current
        // one into `current`, and a zeroed sigaction is a valid value for it
        // to overwrite.
        #[allow(unsafe_code)]
        let current = unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            (libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut current) == 0).then_some(current)
        };
        current.is_some_and(|action| {
            action.sa_sigaction == libc::SIG_IGN || action.sa_flags & libc::SA_NOCLDWAIT != 0
        })
    }

    /// The file to execute for `program` run in `dir`, or for a bare name that
    /// is not on PATH, why there is none.
    ///
    /// The PTY layer's rules, with two changes. A name with a directory part
    /// is a path from `dir` first, as `execvp` and `std::process::Command`
    /// take it. The PTY layer searched PATH for `target/debug/app`, never
    /// the directory the test runs in (#592); PATH is still searched after,
    /// so nothing it found stops being found. And such a name, or an absolute
    /// one, is that file also when it cannot run, so that its exec says why.
    /// The PTY layer said "it does not exist" of a file in a directory that
    /// may not be entered (#1002).
    fn resolve(program: &OsStr, dir: &Path, path: Option<&OsStr>) -> Result<PathBuf, String> {
        let program = Path::new(program);
        let runnable = |file: &Path| !file.is_dir() && executable(file);
        if program.is_absolute() {
            return Ok(program.to_owned());
        }
        // `./x` and `../x` are looked up in `dir` alone.
        if matches!(
            program.components().next(),
            Some(Component::CurDir | Component::ParentDir)
        ) {
            return Ok(dir.join(program));
        }
        // Each PATH entry taken relative to `dir`.
        let along_path = |fits: &dyn Fn(&Path) -> bool| {
            std::env::split_paths(path?)
                .map(|entry| dir.join(entry).join(program))
                .find(|file| fits(file))
        };
        // A bare name along PATH only.
        if program.components().count() == 1 {
            return along_path(&runnable).ok_or_else(|| {
                let there = along_path(&|file| file.exists());
                super::not_on_path(program, path, there.as_deref())
            });
        }
        // `sub/x` in `dir`, then along PATH. Found in neither, it is still
        // `dir`'s file that is meant, so the exec of that file says why it
        // cannot run, with the errno the OS gave: `EACCES` for the
        // `target/debug/app` an artifact download left without its
        // executable bit, `ENOENT` for one that is not there. The PTY layer
        // reported a PATH search instead, the one place not to look (#631).
        let file = dir.join(program);
        if runnable(&file) {
            return Ok(file);
        }
        Ok(along_path(&runnable).unwrap_or(file))
    }

    /// access(2) with `X_OK`, as the PTY layer's resolution asks it: the
    /// kernel's verdict for this process, ACLs and noexec mounts included,
    /// where the mode bits would be a guess. For a directory, whether it can
    /// be entered.
    fn executable(file: &Path) -> bool {
        let Ok(file) = CString::new(file.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `file` is a NUL-terminated string that outlives the call,
        // and access(2) only reads it.
        #[allow(unsafe_code)]
        let status = unsafe { libc::access(file.as_ptr(), libc::X_OK) };
        status == 0
    }

    /// Why the child could not be started. std hands back the errno of
    /// whichever step failed (the fork, a NUL in an argument, entering the
    /// working directory, the session setup, the exec), and the errno alone
    /// does not say which. So the program is blamed only for what the exec
    /// alone could raise, and where the kernel's `ENOENT` or `EACCES` points
    /// at a file that plainly is there, the file it went looking for is
    /// named: the `#!` interpreter of a script, or the loader of a binary.
    /// Anything else reads as std gave it, as the PTY layer's spawn did.
    pub(super) fn explain(error: &io::Error, program: &Path, dir: &Path) -> String {
        let shown = program.display();
        match error.raw_os_error() {
            // Entering the directory fails with these too, and fails first.
            Some(
                libc::ENOENT | libc::EACCES | libc::ENOTDIR | libc::ELOOP | libc::ENAMETOOLONG,
            ) if !dir.is_dir() || !executable(dir) => {
                format!("cannot enter {}: {error}", dir.display())
            }
            Some(libc::ENOENT) if program.is_file() => match interpreter(program) {
                Ok(Some(interpreter)) if !present(dir, &interpreter) => format!(
                    "cannot execute {shown}: its #! interpreter {interpreter:?} does not exist"
                ),
                Ok(Some(interpreter)) => format!(
                    "cannot execute {shown}: {error}; its #! interpreter {interpreter:?} \
                     exists, so what is missing is something the interpreter needs"
                ),
                Ok(None) => format!(
                    "cannot execute {shown}: {error}; the file exists, so what is missing \
                     is its dynamic loader"
                ),
                Err(_) => format!(
                    "cannot execute {shown}: {error}; the file exists, so what is missing \
                     is its #! interpreter or its dynamic loader"
                ),
            },
            Some(libc::EACCES) => match no_regular_file(program) {
                Some(kind) => format!("cannot execute {shown}: it is {kind}"),
                None if program.is_file() && !executable(program) => {
                    format!("cannot execute {shown}: it is not executable: {error}")
                }
                None => match interpreter(program) {
                    Ok(Some(interpreter)) if !runnable(dir, &interpreter) => format!(
                        "cannot execute {shown}: its #! interpreter {interpreter:?} is not \
                         an executable file"
                    ),
                    _ => format!("cannot execute {shown}: {error}"),
                },
            },
            Some(libc::ENOEXEC) => match head(program) {
                Ok(head) if head.is_empty() => {
                    format!("cannot execute {shown}: {error}; the file is empty")
                }
                // The shell was tried.
                Ok(_) if is_for_the_shell(program) => format!(
                    "cannot execute {shown}: {error}; it has no #! line, and {SHELL}, which \
                     reads such a file, cannot be started"
                ),
                Ok(head) => match named_interpreter(&head) {
                    Some(interpreter) => format!(
                        "cannot execute {shown}: {error}; its #! interpreter {interpreter:?} \
                         is no program for this system, or the #! line is too long"
                    ),
                    None => format!(
                        "cannot execute {shown}: {error}; it was built for another processor \
                         or system, or it is damaged"
                    ),
                },
                Err(_) => format!("cannot execute {shown}: {error}"),
            },
            // What macOS says of a program for another processor, and of a
            // damaged one.
            #[cfg(target_os = "macos")]
            Some(libc::EBADARCH | libc::EBADEXEC | libc::EBADMACHO | libc::ESHLIBVERS) => {
                format!("cannot execute {shown}: {error}")
            }
            Some(
                libc::ENOENT
                | libc::E2BIG
                | libc::ETXTBSY
                | libc::EISDIR
                | libc::ENOTDIR
                | libc::ELOOP
                | libc::ENAMETOOLONG,
            ) => format!("cannot execute {shown}: {error}"),
            _ => error.to_string(),
        }
    }

    /// What `file` is, if it is there and not a regular file, the one kind
    /// execve(2) runs. It refuses the others with `EACCES`, a directory
    /// included (not `EISDIR`), and "Permission denied" sends the reader to
    /// a mode `chmod +x` cannot fix (#839). Nor is there a `#!` line to look
    /// for in one: opening a named pipe waits for a writer (#951).
    fn no_regular_file(file: &Path) -> Option<&'static str> {
        let kind = std::fs::metadata(file).ok()?.file_type();
        if kind.is_file() {
            None
        } else if kind.is_dir() {
            Some("a directory")
        } else if kind.is_fifo() {
            Some("a named pipe")
        } else if kind.is_socket() {
            Some("a socket")
        } else {
            Some("not a regular file")
        }
    }

    /// Whether an interpreter path names something, looked up as the kernel
    /// looks it up: relative to the directory the child runs in.
    fn present(dir: &Path, interpreter: &Path) -> bool {
        !interpreter.as_os_str().is_empty() && dir.join(interpreter).exists()
    }

    /// Whether an interpreter path names a file the kernel would execute.
    fn runnable(dir: &Path, interpreter: &Path) -> bool {
        let file = dir.join(interpreter);
        present(dir, interpreter) && file.is_file() && executable(&file)
    }

    /// The beginning of `file`, as much as any kernel looks at.
    fn head(file: &Path) -> io::Result<Vec<u8>> {
        let mut head = Vec::with_capacity(512);
        // Without waiting, should a named pipe have taken the file's place
        // since it was looked at: this runs under the lifecycle lock (#951).
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(file)?
            .take(512)
            .read_to_end(&mut head)?;
        Ok(head)
    }

    /// Whether a file that the kernel does not execute is text for the shell
    /// to read. Not an empty one, as an interrupted build leaves it, nor one
    /// with a NUL byte in its first line, as every binary has; bash draws the
    /// line there as well. And not a script that names another interpreter.
    fn is_for_the_shell(file: &Path) -> bool {
        head(file).is_ok_and(|head| {
            let first_line = head.split(|&b| b == b'\n').next().unwrap_or_default();
            !head.is_empty()
                && !first_line.contains(&b'\0')
                && named_interpreter(&head).is_none_or(|name| name.as_os_str().is_empty())
        })
    }

    /// The interpreter a script names, `Ok(None)` for a file that is not a
    /// script, and `Err` for one that cannot be read, which may be either.
    fn interpreter(file: &Path) -> io::Result<Option<PathBuf>> {
        head(file).map(|head| named_interpreter(&head))
    }

    /// What a script's `#!` line names, read the way the kernel reads it:
    /// the first word after `#!` on the first line, ended by a space, a tab
    /// or a NUL, and on macOS by a `#` as well. A `\r` stays part of the
    /// name, which is why a script saved with CRLF line endings cannot run.
    fn named_interpreter(head: &[u8]) -> Option<PathBuf> {
        let rest = head.strip_prefix(b"#!")?;
        let line_end =
            |b: &u8| matches!(b, b'\n' | b'\0') || (cfg!(target_os = "macos") && *b == b'#');
        let line = rest.split(line_end).next().unwrap_or_default();
        let name = line
            .split(|&b| b == b' ' || b == b'\t')
            .find(|word| !word.is_empty())
            .unwrap_or_default();
        Some(PathBuf::from(OsStr::from_bytes(name)))
    }
}

/// Starting the child with `posix_spawn`, where the C library can do all of
/// it: glibc since 2.34.
///
/// A `fork` copies the page tables of the test process while every other
/// start and end of a terminal waits for the lifecycle lock, so a start took
/// 1 ms in a small process and 30 ms in one that held a gigabyte (#1003).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod without_fork {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString, OsStr};
    use std::io;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::sync::OnceLock;

    use portable_pty::{Child, ChildKiller, ExitStatus};

    use super::unix::{Start, DEFAULT_SIGNALS};

    type Actions = *mut libc::posix_spawn_file_actions_t;
    type Chdir = unsafe extern "C" fn(Actions, *const libc::c_char) -> libc::c_int;
    type CloseFrom = unsafe extern "C" fn(Actions, libc::c_int) -> libc::c_int;

    /// The two steps that came to glibc later than what Rust itself asks for
    /// (2.17).
    pub(super) struct Newer {
        /// `posix_spawn_file_actions_addchdir_np`, since 2.29.
        chdir: Chdir,
        /// `posix_spawn_file_actions_addclosefrom_np`, since 2.34.
        close_from: CloseFrom,
    }

    /// Start the child on the terminal `tty`, or `None` where this way is not
    /// to be used. glibc returns once the exec has been carried out or has
    /// failed, so an error means that nothing runs.
    pub(super) fn spawn(start: &Start, tty: &Path) -> Option<io::Result<Spawned>> {
        let newer = usable()?;
        let tty = CString::new(tty.as_os_str().as_bytes()).ok()?;
        Some(posix_spawn(start, &tty, newer))
    }

    /// What this way needs, where it can be used. Found out once in a
    /// process.
    pub(super) fn usable() -> Option<&'static Newer> {
        static NEWER: OnceLock<Option<Newer>> = OnceLock::new();
        NEWER
            .get_or_init(|| newer().filter(|newer| fails_as_it_should(Path::new(TRIAL), newer)))
            .as_ref()
    }

    /// Looked up at run time, because a binary that names the two does not
    /// even link against an older glibc.
    fn newer() -> Option<Newer> {
        // SAFETY: the names end in a NUL. A symbol that is not null is the
        // function of that name, and its type is the one glibc declares.
        #[allow(unsafe_code)]
        unsafe {
            let find = |name: &CStr| {
                let found = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
                (!found.is_null()).then_some(found)
            };
            let chdir = find(c"posix_spawn_file_actions_addchdir_np")?;
            let close_from = find(c"posix_spawn_file_actions_addclosefrom_np")?;
            Some(Newer {
                chdir: std::mem::transmute::<*mut libc::c_void, Chdir>(chdir),
                close_from: std::mem::transmute::<*mut libc::c_void, CloseFrom>(close_from),
            })
        }
    }

    /// No system can execute this, and each gives the same reason: `ENOTDIR`.
    const TRIAL: &str = "/dev/null/x";

    /// Whether a program that cannot be executed is reported at all.
    ///
    /// glibc learns of it through memory that it shares with the child. Under
    /// qemu's user mode and valgrind the child gets a copy instead, and every
    /// start is a success. So [`TRIAL`] is started, once in a process.
    fn fails_as_it_should(file: &Path, newer: &Newer) -> bool {
        let trial = Start::new(file, &[OsStr::new("x")], &BTreeMap::new(), Path::new("/"));
        let Ok(trial) = trial else {
            return false;
        };
        match posix_spawn(&trial, c"/dev/null", newer) {
            // Nothing else would do: a system that refuses one of the steps
            // before the exec has to take the other way.
            Err(error) => error.raw_os_error() == Some(libc::ENOTDIR),
            Ok(mut child) => {
                let _ = child.wait();
                false
            }
        }
    }

    fn posix_spawn(start: &Start, tty: &CStr, newer: &Newer) -> io::Result<Spawned> {
        let ok = |errno: libc::c_int| match errno {
            0 => Ok(()),
            errno => Err(io::Error::from_raw_os_error(errno)),
        };
        // Their type is not the same in every version of the libc crate that
        // the manifest allows.
        #[allow(clippy::unnecessary_cast)]
        let flags = libc::POSIX_SPAWN_SETSID as libc::c_int
            | libc::POSIX_SPAWN_SETSIGDEF as libc::c_int
            | libc::POSIX_SPAWN_SETSIGMASK as libc::c_int;
        let mut pid = 0;
        // SAFETY: `start` and `tty` keep every string and list alive during
        // the calls, and each ends in a NUL or a null pointer. The actions
        // and the attributes are initialised before anything else is done
        // with them and destroyed once after it, and nothing keeps a pointer
        // to them.
        #[allow(unsafe_code)]
        unsafe {
            let mut actions = MaybeUninit::uninit();
            let actions = actions.as_mut_ptr();
            ok(libc::posix_spawn_file_actions_init(actions))?;
            let mut attributes = MaybeUninit::uninit();
            let attributes = attributes.as_mut_ptr();
            let started = ok(libc::posix_spawnattr_init(attributes)).and_then(|()| {
                let started = (|| {
                    // What the closure of the other way does, in the same
                    // order.
                    let mut signals = MaybeUninit::<libc::sigset_t>::uninit();
                    libc::sigemptyset(signals.as_mut_ptr());
                    ok(libc::posix_spawnattr_setsigmask(
                        attributes,
                        signals.as_ptr(),
                    ))?;
                    for signal in DEFAULT_SIGNALS {
                        libc::sigaddset(signals.as_mut_ptr(), signal);
                    }
                    ok(libc::posix_spawnattr_setsigdefault(
                        attributes,
                        signals.as_ptr(),
                    ))?;
                    // The session is made before the actions are carried out,
                    // and the first terminal opened in a session that has
                    // none becomes its controlling terminal.
                    ok(libc::posix_spawnattr_setflags(
                        attributes,
                        flags as libc::c_short,
                    ))?;
                    ok(libc::posix_spawn_file_actions_addopen(
                        actions,
                        0,
                        tty.as_ptr(),
                        libc::O_RDWR,
                        0,
                    ))?;
                    ok(libc::posix_spawn_file_actions_adddup2(actions, 0, 1))?;
                    ok(libc::posix_spawn_file_actions_adddup2(actions, 0, 2))?;
                    // Before the descriptors are closed, because one of them
                    // may lead to the directory (`/proc/self/fd/9`).
                    ok((newer.chdir)(actions, start.dir.as_ptr()))?;
                    ok((newer.close_from)(actions, 3))?;
                    ok(libc::posix_spawn(
                        &mut pid,
                        start.file.as_ptr(),
                        actions,
                        attributes,
                        start.argv.as_ptr(),
                        start.envp.as_ptr(),
                    ))
                })();
                libc::posix_spawnattr_destroy(attributes);
                started
            });
            libc::posix_spawn_file_actions_destroy(actions);
            started?;
        }
        Ok(Spawned { pid, status: None })
    }

    /// A child of this process by its pid, which std's `Child` cannot be made
    /// from.
    #[derive(Debug)]
    pub(super) struct Spawned {
        pid: libc::pid_t,
        /// Set once the child has been reaped, when its pid may become
        /// another process's.
        status: Option<std::process::ExitStatus>,
    }

    impl Spawned {
        fn wait_with(&mut self, options: libc::c_int) -> io::Result<Option<ExitStatus>> {
            while self.status.is_none() {
                let mut status = 0;
                // SAFETY: waitpid writes one int. The pid is the child's as
                // long as it has not been reaped.
                #[allow(unsafe_code)]
                let reaped = unsafe { libc::waitpid(self.pid, &mut status, options) };
                if reaped == self.pid {
                    self.status = Some(std::process::ExitStatus::from_raw(status));
                } else if reaped == 0 {
                    return Ok(None);
                } else {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            }
            Ok(self.status.map(ExitStatus::from))
        }
    }

    impl Child for Spawned {
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.wait_with(libc::WNOHANG)
        }

        fn wait(&mut self) -> io::Result<ExitStatus> {
            self.wait_with(0)?
                .ok_or_else(|| io::Error::other("waitpid returned without a status"))
        }

        fn process_id(&self) -> Option<u32> {
            u32::try_from(self.pid).ok()
        }
    }

    /// Only because [`Child`] asks for it. A terminal signals its child in
    /// one place, which first makes sure that the pid is still the child's.
    impl ChildKiller for Spawned {
        fn kill(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(Self { ..*self })
        }
    }

    /// Both cases in which the `fork` has to be taken for all, imitated: a
    /// start that is reported as a success whatever becomes of it, and a
    /// system that refuses one of the steps (#1003).
    #[test]
    fn only_a_posix_spawn_that_reports_the_failure_is_used() {
        extern "C" fn refused(_: Actions, _: libc::c_int) -> libc::c_int {
            libc::EPERM
        }
        // An older glibc does not have the two calls.
        let Some(newer) = newer() else { return };
        assert!(fails_as_it_should(Path::new(TRIAL), &newer));
        assert!(!fails_as_it_should(Path::new("/bin/sh"), &newer));
        let refusing = Newer {
            close_from: refused,
            ..newer
        };
        assert!(!fails_as_it_should(Path::new(TRIAL), &refusing));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::sync::{mpsc, Arc, Mutex, PoisonError};
    use std::thread;
    use std::time::Duration;

    use portable_pty::{CommandBuilder, PtySize};

    /// What a child sees of how it was started: argv[0], on Linux the signals
    /// it blocks, ignores and catches, the working directory, the environment
    /// (its names, and a checksum of the whole, so that a failure never prints
    /// a value), the descriptors it holds, the umask, and whether it leads a
    /// process group that is the PTY's foreground one with the PTY as its
    /// controlling terminal. It then waits for a line, so that nothing it
    /// printed can be lost to an exit before the read.
    ///
    /// Signals up to 28 only: a glibc before 2.38 leaves two of its own, 32
    /// and 33, ignored in whatever `posix_spawn` starts.
    const PROBE: &str = r#"printf 'argv0=%s\n' "$0"
grep -s '^Sig[BIC]' /proc/self/status | sed 's/[0-9a-f]\{9\}\([0-9a-f]\{7\}\)$/\1/'
pwd
env | sed 's/=.*//' | LC_ALL=C sort | tr '\n' ' '; echo
env | LC_ALL=C sort | cksum
ls /dev/fd | tr '\n' ' '; echo
umask
[ "$(ps -o pgid= -p $$ | tr -d ' ')" = "$$" ] && echo group-leader
[ "$(ps -o tpgid= -p $$ | tr -d ' ')" = "$$" ] && echo foreground
exec 3</dev/tty && echo controlling-tty
echo probe-finished
read _"#;

    /// Who starts the probe.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Through {
        /// termlens, the way it takes on this system.
        Termlens,
        /// termlens with `fork`, which is the way above wherever
        /// `posix_spawn` cannot do it.
        Fork,
        PtyLayer,
    }

    /// Run [`PROBE`] in a fresh PTY, started by `through`, and return what it
    /// printed. The probe runs on a thread of its own under a deadline, so a
    /// probe that hangs fails, naming the step it hung in, what it had
    /// printed, and how the shell and the terminal stood, instead of stalling
    /// the suite until the CI job's limit.
    fn probe(through: Through) -> Result<String, String> {
        let progress = Arc::new(Mutex::new(Probe::default()));
        let (done, outcome) = mpsc::channel();
        let shared = Arc::clone(&progress);
        thread::spawn(move || {
            let _ = done.send(run_probe(through, &shared));
        });
        match outcome.recv_timeout(Duration::from_secs(60)) {
            Ok(printed) => Ok(printed),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let state = progress.lock().unwrap_or_else(PoisonError::into_inner);
                let shell = state.pid.map_or_else(String::new, |pid| {
                    run(
                        "ps",
                        &[
                            "-o",
                            "pid=,stat=,pgid=,tpgid=,wchan=",
                            "-p",
                            &pid.to_string(),
                        ],
                    )
                });
                let tty = state.tty.as_ref().map_or_else(String::new, |tty| {
                    let flag = if cfg!(target_os = "macos") {
                        "-f"
                    } else {
                        "-F"
                    };
                    run("stty", &[flag, &tty.to_string_lossy(), "-a"])
                });
                Err(format!(
                    "hung while {}, having printed:\n{}\nthe shell (ps): {shell}\nthe terminal \
                     (stty): {tty}",
                    state.step,
                    String::from_utf8_lossy(&state.seen)
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("failed; its panic is above".into()),
        }
    }

    fn run(program: &str, args: &[&str]) -> String {
        std::process::Command::new(program)
            .args(args)
            .output()
            .map_or_else(
                |error| error.to_string(),
                |out| {
                    String::from_utf8_lossy(&out.stdout).into_owned()
                        + &String::from_utf8_lossy(&out.stderr)
                },
            )
    }

    #[derive(Default)]
    struct Probe {
        step: &'static str,
        seen: Vec<u8>,
        pid: Option<u32>,
        tty: Option<std::path::PathBuf>,
    }

    type Progress = Arc<Mutex<Probe>>;

    fn step(progress: &Progress, now: &'static str) {
        progress.lock().unwrap_or_else(PoisonError::into_inner).step = now;
    }

    fn run_probe(through: Through, progress: &Progress) -> String {
        step(progress, "opening the PTY");
        let (pair, lifecycle) = crate::terminal::open_pty(PtySize {
            rows: 80,
            cols: 300,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("a PTY opens");
        progress.lock().unwrap_or_else(PoisonError::into_inner).tty = pair.master.tty_name();
        let mut cmd = CommandBuilder::new("sh");
        cmd.args(["-c", PROBE]);
        cmd.cwd(std::env::current_dir().expect("a working directory"));
        let env = [(OsString::from("TERM"), OsString::from("xterm-256color"))];
        for (key, value) in &env {
            cmd.env(key, value);
        }
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let mut writer = pair.master.take_writer().expect("a writer");
        step(progress, "spawning sh");
        let mut child = if through == Through::PtyLayer {
            pair.slave.spawn_command(cmd).expect("sh starts")
        } else {
            let fork = through == Through::Fork;
            super::unix::spawn(pair.master.as_ref(), &cmd, false, &env, fork)
                .expect("termlens's own spawn takes this command")
                .expect("sh starts")
        };
        progress.lock().unwrap_or_else(PoisonError::into_inner).pid = child.process_id();
        drop(pair.slave);
        drop(lifecycle);

        // Read up to the marker's line ending, not just the marker: a read
        // that stops between the two leaves one side a line shorter.
        step(progress, "reading what sh printed");
        let mut seen = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&seen)
            .replace("\r\n", "\n")
            .contains("probe-finished\n")
        {
            let read = reader.read(&mut chunk).expect("the PTY reads");
            assert!(
                read > 0,
                "the probe ended early:\n{}",
                String::from_utf8_lossy(&seen)
            );
            seen.extend_from_slice(&chunk[..read]);
            progress
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .seen
                .extend_from_slice(&chunk[..read]);
        }
        step(progress, "answering sh's read");
        writer.write_all(b"\n").expect("the PTY writes");
        // Drained to the end, as a Terminal's reader drains: the terminal
        // echoes the line, and on macOS a process exiting with output still
        // queued waits for it to be read, so an unread echo is a shell that
        // never finishes exiting.
        step(progress, "draining the terminal");
        let mut rest = Vec::new();
        let _ = reader.read_to_end(&mut rest);
        step(progress, "waiting for sh to exit");
        child.wait().expect("sh exits");
        // Every handle on the master closes under the lifecycle lock, as a
        // Terminal's do: on macOS the last close revokes the device, and a
        // revoke landing after the next probe has opened the same, recycled
        // device would hang up that probe's session.
        step(progress, "closing the PTY");
        let teardown = crate::terminal::pty_lifecycle_guard();
        drop(writer);
        drop(reader);
        drop(pair.master);
        drop(teardown);
        String::from_utf8_lossy(&seen).replace("\r\n", "\n")
    }

    /// A working directory that is gone by the time of the spawn is an error
    /// (#935). The builder has found it there before, and the PTY layer runs
    /// the child in its home directory when it is not, without a word; so
    /// did termlens's own spawn.
    #[test]
    fn a_working_directory_that_is_gone_is_an_error() {
        let gone = std::env::temp_dir().join(format!("termlens-gone-{}", std::process::id()));
        for dir in [gone, "/dev/null".into()] {
            let (pair, _lifecycle) =
                crate::terminal::open_pty(PtySize::default()).expect("a PTY opens");
            let mut cmd = CommandBuilder::new("sh");
            cmd.args(["-c", "exit 0"]);
            cmd.cwd(&dir);
            match super::spawn_child(&pair, cmd, false, &[]) {
                Err(reason) => assert!(
                    reason.starts_with(&format!("cannot enter {}: ", dir.display())),
                    "{reason}"
                ),
                Ok(mut child) => {
                    let _ = child.wait();
                    panic!("the child ran somewhere else than in {}", dir.display());
                }
            }
        }
    }

    /// Without a PATH, which a test process can be started without, there is
    /// nowhere to look for a bare name, and the error says what to do.
    #[test]
    fn a_bare_name_without_a_path_says_what_to_do() {
        let (pair, _lifecycle) =
            crate::terminal::open_pty(PtySize::default()).expect("a PTY opens");
        let mut cmd = CommandBuilder::new("sh");
        cmd.args(["-c", "exit 0"]);
        cmd.cwd("/");
        cmd.env_remove("PATH");
        match super::spawn_child(&pair, cmd, false, &[]) {
            Err(reason) => assert_eq!(
                reason,
                "there is no PATH to look for `sh` in — give an absolute path, or set a PATH \
                 with .env(\"PATH\", …)"
            ),
            Ok(mut child) => {
                let _ = child.wait();
                panic!("it was found without a PATH");
            }
        }
    }

    /// termlens starts the child the PTY layer would have started, as far as
    /// the child can tell, and each of its two ways does. So a portable-pty
    /// release that changes its spawn fails here instead of drifting apart
    /// from this one, and the `fork` is tried also where no other test would
    /// reach it.
    #[test]
    fn the_child_cannot_tell_which_spawn_started_it() {
        let theirs = probe(Through::PtyLayer).unwrap_or_else(|problem| panic!("{problem}"));
        for through in [Through::Termlens, Through::Fork] {
            let ours = probe(through).unwrap_or_else(|problem| panic!("{through:?}: {problem}"));
            assert!(
                ours.contains("group-leader\nforeground\ncontrolling-tty\nprobe-finished"),
                "{through:?}: the probe did not run to the end:\n{ours}"
            );
            assert_eq!(ours, theirs, "{through:?}");
        }
    }

    /// The same in a process that has no `SHELL`, as under cron and in some
    /// containers. The PTY layer then sets the login shell for the child.
    #[test]
    fn a_process_without_a_shell_variable_starts_the_same_child() {
        let output = std::process::Command::new(std::env::current_exe().expect("this binary"))
            .args(["--exact", "--nocapture"])
            .arg("spawn::tests::the_child_cannot_tell_which_spawn_started_it")
            .env_remove("SHELL")
            .output()
            .expect("this binary runs again");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A script without a `#!` line is read by the shell, whichever way starts
    /// it, and has its terminal there. macOS closes the terminal as the first
    /// child that had it exits, so the shell has to be tried by the same one.
    #[test]
    fn the_shell_reads_a_script_without_an_interpreter_line_either_way() {
        let script = std::env::temp_dir().join(format!("termlens-script-{}", std::process::id()));
        // Written by a shell of its own. A process that another thread starts
        // while this one has the file open for writing would hold it open,
        // and nobody can execute it then.
        let written = std::process::Command::new("sh")
            .args(["-c", r#"printf '%s\n' "$2" > "$1" && chmod 755 "$1""#, "sh"])
            .arg(&script)
            .arg(r#"[ "$1" = one ] && [ -t 0 ] && exec 3<>/dev/tty && exit 7"#)
            .status()
            .expect("sh runs");
        assert!(written.success());
        for fork in [false, true] {
            let (pair, _lifecycle) =
                crate::terminal::open_pty(PtySize::default()).expect("a PTY opens");
            let mut cmd = CommandBuilder::new(&script);
            cmd.arg("one");
            cmd.cwd(std::env::temp_dir());
            let mut child = super::unix::spawn(pair.master.as_ref(), &cmd, false, &[], fork)
                .expect("termlens's own spawn takes this command")
                .unwrap_or_else(|reason| panic!("fork: {fork}: {reason}"));
            let status = child.wait().expect("sh exits");
            assert_eq!(status.exit_code(), 7, "fork: {fork}");
        }
        // And where there is no shell, that is what is missing.
        let refused = std::io::Error::from_raw_os_error(libc::ENOEXEC);
        let reason = super::unix::explain(&refused, &script, &std::env::temp_dir());
        assert!(
            reason.ends_with("/bin/sh, which reads such a file, cannot be started"),
            "{reason}"
        );
        let _ = std::fs::remove_file(&script);
    }
}
