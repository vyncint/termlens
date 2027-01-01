//! Error types. The prime directive: when a wait fails in CI, the log must
//! show what the terminal actually looked like — so timeout/EOF errors embed
//! a full [`Screen`] snapshot and render it in their `Display` output.
//!
//! The same screens reach a directory when `TERMLENS_ARTIFACT_DIR` is set
//! (#251), so a step after the tests can render them into the pull request
//! rather than leaving them in the log; see [`Error`].

use std::panic::Location;
use std::time::Duration;

use crate::Screen;

/// Convenience alias for `std::result::Result<T, termlens::Error>`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors returned by [`Terminal`](crate::Terminal) operations.
///
/// # What a failed test prints
///
/// The first line of an error from a [`Terminal`](crate::Terminal) ends with
/// the file and line that called it: a wait, a key, a click or a resize, and
/// all but an [`Io`](Error::Io) error. Mark a helper of your own
/// `#[track_caller]` to name its caller there.
///
/// `Debug` writes the same text as `Display`: the message, and under it the
/// screen. So a test that ends in `?`, or that calls `unwrap()`, shows this
/// when it fails:
///
/// ```text
/// Error: timed out after 1s: the condition of `wait_until` never became true (tests/screen.rs:9)
/// --- screen at timeout ---
/// size: 40x2  cursor: 0,22
/// What is your name? Ada
///
/// ```
///
/// The lines from `size:` on are a saved screen. `termlens render` and
/// `termlens diff` read them as they are.
///
/// ["When a test fails"](https://github.com/vyncint/termlens/blob/main/docs/WHEN-A-TEST-FAILS.md)
/// says what each message means, and what to do.
///
/// # `TERMLENS_ARTIFACT_DIR`
///
/// Every variant that carries a [`Screen`] prints it, so a CI log shows
/// what the application displayed. When the environment variable
/// `TERMLENS_ARTIFACT_DIR` names a directory, the same screen is also
/// written there as it is embedded: `<test>-<n>.screen.json` with the
/// `serde` feature, `<test>-<n>.screen.txt` (the `with_styles` rendering,
/// which [`Screen::parse`] reads back) without, where `<test>` is the
/// current thread's name — under `cargo test`, the test's path — and `<n>`
/// counts this process's screens from 1, stepping past any name already in
/// the directory: a file there is never replaced, so two test binaries
/// with a test of the same name each leave their own. A name is kept to
/// ASCII letters, digits, `-` and `_`, and one past 222 bytes is cut to its
/// first 200 and 16 hex digits of a hash of the whole, so the file name
/// fits the 255 bytes a filesystem allows (#773). Give it an absolute
/// path: a relative one is taken against the test process's working
/// directory, and `cargo test` runs each test binary in its own package's
/// directory, so in a workspace each crate's screens land in that crate's
/// directory rather than in one place (#712). Every such
/// error is recorded, an expected one included: a test that asserts a
/// timeout or EOF leaves that screen in the directory too, so set the
/// variable for the steps whose failures you want to see (#596). Unset, the
/// hook is one environment read and nothing else; insta's `.snap.new`
/// files stay where insta puts them. This repository's `report` action
/// (`.github/actions/report`) renders that directory into a pull
/// request's step summary.
///
/// # Matching a variant
///
/// Each variant but [`Io`](Error::Io) is `#[non_exhaustive]`, like the enum:
/// write `..` in the pattern, and a field that a later release adds does not
/// stop the test from compiling.
///
/// ```
/// use termlens::{Error, Screen};
///
/// match Screen::parse("size: 4x1  cursor: 0,0\ntoo wide\n") {
///     Err(Error::Parse { message, line, .. }) => {
///         assert_eq!(line, Some(2));
///         assert!(message.contains("wider than the 4 columns"), "{message}");
///     }
///     other => panic!("{other:?}"),
/// }
/// ```
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A `wait_*` call ran past its deadline. The screen at the moment of
    /// the timeout is embedded and printed, so a CI log alone is enough to
    /// see what the application was actually showing.
    #[error(
        "{}\n--- screen at timeout ---\n{screen}",
        timed_out(.timeout, .waiting_for)
    )]
    #[non_exhaustive]
    Timeout {
        /// Human description of what was awaited, and on its first line the
        /// file and line of the wait.
        waiting_for: String,
        /// The deadline that expired.
        timeout: Duration,
        /// The screen when the deadline expired.
        screen: Screen,
    },

    /// The PTY reached end-of-file (the child exited or closed its
    /// terminal) while a wait's condition was still unmet. Waiting longer
    /// can never succeed, so this fails fast instead of burning the full
    /// timeout.
    ///
    /// The first line says what became of the program: `the program has
    /// ended: exit code 3`, `the program has ended: killed by signal:
    /// Segmentation fault`, or that it closed its terminal and is still
    /// running (#996).
    /// [`wait_exit`](crate::Terminal::wait_exit) still returns the status
    /// afterwards.
    #[error(
        "{}\n--- final screen ---\n{screen}",
        terminal_closed(.waiting_for)
    )]
    #[non_exhaustive]
    Eof {
        /// Human description of what was awaited, and on its first line what
        /// became of the program, and the file and line of the wait.
        waiting_for: String,
        /// The final screen contents.
        screen: Screen,
    },

    /// Spawning the child process failed.
    #[error("failed to spawn `{command}`: {reason}")]
    #[non_exhaustive]
    Spawn {
        /// The command line that failed to spawn.
        command: String,
        /// The underlying PTY/OS error.
        reason: String,
    },

    /// A PTY control operation (open, resize, reader/writer setup) failed.
    #[error("PTY error: {message}")]
    #[non_exhaustive]
    Pty {
        /// What failed, and what the OS said.
        message: String,
    },

    /// An OS-level I/O error (e.g. while waiting on the child process).
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    /// A terminal size argument is invalid and was rejected before anything
    /// was spawned or sent to the child.
    #[error("invalid terminal size: {message}")]
    #[non_exhaustive]
    Size {
        /// The size asked for, and the limit it breaks.
        message: String,
    },

    /// The VT emulator panicked while processing the child's output, so the
    /// grid stopped advancing at the screen embedded here.
    ///
    /// The emulation runs on the reader thread, where a panic propagates
    /// nowhere: before this existed the drain simply died, every later
    /// snapshot returned the same frozen screen, and each wait ran to its
    /// deadline reporting a predicate that was never going to become true.
    /// A wait now fails immediately and says why. The screen is the last one
    /// taken before the failure, by a wait or by
    /// [`Terminal::screen`](crate::Terminal::screen): what the test last
    /// saw (#775). The emulator is not asked again, because its state after
    /// a panic means nothing, so the screen may be older than the output
    /// that reached it after that.
    #[error(
        "the terminal emulator failed and the screen stopped advancing: {detail}\n\
         --- last screen before the failure ---\n{screen}"
    )]
    #[non_exhaustive]
    Emulator {
        /// The panic message from the emulator, and on its first line the file
        /// and line of the call that met it.
        detail: String,
        /// The last screen taken before the emulator failed.
        screen: Screen,
    },

    /// Typed input or control the child cannot receive — e.g. a mouse
    /// click while the application never enabled mouse tracking (sending
    /// it anyway would feed the app bytes it would misparse as garbage
    /// keys), or a signal to a child that has already exited (it would do
    /// nothing, and once the child is reaped its pid may belong to someone
    /// else).
    #[error("input not receivable: {message}")]
    #[non_exhaustive]
    Input {
        /// What was sent, and why the child cannot receive it.
        message: String,
    },

    /// A saved screen could not be read back by [`Screen::parse`]: the text
    /// is not in the [format of a saved
    /// screen](https://github.com/vyncint/termlens/blob/main/docs/SNAPSHOT-FORMAT.md).
    #[error("could not parse a saved screen: {}", in_line(.line, .message))]
    #[non_exhaustive]
    Parse {
        /// What is wrong there, and mostly what was expected.
        message: String,
        /// The line of the text it is about, the first being 1. `None` where
        /// there is no line to name: for an empty text.
        line: Option<usize>,
    },

    /// Typed input could not be delivered: the child is gone and the OS
    /// tore the terminal down, or it stopped reading its input, or reads it
    /// more slowly than the deadline allows, and the write gave up at the
    /// terminal's deadline rather than blocking forever. On Windows the
    /// last two cannot be told apart: ConPTY takes input in whether or not
    /// the application reads it, and the message says only that the input
    /// was still going in.
    ///
    /// Distinct from [`Error::Input`] on purpose. `Input` means the
    /// application cannot make sense of these bytes — a test bug. This
    /// means the bytes could not be handed over at all, which is a fact
    /// about the child rather than about the test, so the screen at the
    /// moment of the failure is embedded the way a timeout's is.
    ///
    /// A write that gave up at the deadline is **not withdrawn**: the bytes
    /// not yet written stay queued and reach the application, in order, if
    /// it ever reads again, and input sent afterwards waits behind them —
    /// failing the same way while the queue does not move. So a retry types
    /// its input twice, and "the application never got these bytes" is not
    /// what this error says (#590). A write the child released the terminal
    /// under is the exception: it fails as the terminal closes, and nothing
    /// can read what it had not written (#770).
    ///
    /// Of a program that has ended, the message says how it did, as
    /// [`Error::Eof`] does.
    #[error("failed to send {what}\n--- screen at the failed write ---\n{screen}")]
    #[non_exhaustive]
    Write {
        /// What was being sent, which command it was going to, why the write
        /// failed, and the file and line of the call.
        what: Box<str>,
        /// The screen when the write failed.
        screen: Screen,
    },
}

/// The readable message, as [`Display`](std::fmt::Display) writes it. A
/// failed test prints this form: one that ends in `?` does, and so do
/// `unwrap()` and `expect()` (#1015).
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// How `waiting_for` begins when what a wait awaited is the caller's closure,
/// which no message can describe: it is called by the wait that was given it.
pub(crate) const CONDITION_OF: &str = "the condition of `";

/// Splits such a `waiting_for` behind the name of the wait.
fn condition(waiting_for: &str) -> Option<(&str, &str)> {
    let name = waiting_for.strip_prefix(CONDITION_OF)?.find('`')?;
    Some(waiting_for.split_at(CONDITION_OF.len() + name + 1))
}

/// The first line of [`Error::Timeout`].
fn timed_out(timeout: &Duration, waiting_for: &str) -> String {
    match condition(waiting_for) {
        Some((what, rest)) => {
            format!("timed out after {timeout:?}: {what} never became true{rest}")
        }
        None => format!("timed out after {timeout:?} while waiting for {waiting_for}"),
    }
}

/// The first line of [`Error::Eof`].
fn terminal_closed(waiting_for: &str) -> String {
    match condition(waiting_for) {
        Some((what, rest)) => {
            format!("terminal closed (EOF) before {what} became true{rest}")
        }
        None => format!("terminal closed (EOF) while waiting for {waiting_for}"),
    }
}

/// The text of [`Error::Parse`], behind the number of its line.
fn in_line(line: &Option<usize>, message: &str) -> String {
    match line {
        Some(line) => format!("line {line}: {message}"),
        None => message.to_owned(),
    }
}

impl Error {
    pub(crate) fn pty(message: impl Into<String>) -> Self {
        Error::Pty {
            message: message.into(),
        }
    }

    pub(crate) fn size(message: impl Into<String>) -> Self {
        Error::Size {
            message: message.into(),
        }
    }

    pub(crate) fn input(message: impl Into<String>) -> Self {
        Error::Input {
            message: message.into(),
        }
    }

    pub(crate) fn parse(line: impl Into<Option<usize>>, message: impl Into<String>) -> Self {
        Error::Parse {
            message: message.into(),
            line: line.into(),
        }
    }

    /// The screen embedded in [`Error::Timeout`], [`Error::Eof`],
    /// [`Error::Emulator`] or [`Error::Write`], if any.
    #[must_use]
    pub fn screen(&self) -> Option<&Screen> {
        match self {
            Error::Timeout { screen, .. }
            | Error::Eof { screen, .. }
            | Error::Emulator { screen, .. }
            | Error::Write { screen, .. } => Some(screen),
            _ => None,
        }
    }

    /// Adds the file and line of the call to the message, so that a test
    /// ending in `?` says which of its calls it was (#995, #996). It goes at
    /// the end of the first line: `wait_frame` can put a comparison of frames
    /// below. [`Error::Io`] has no message of ours to add it to, and a spawn
    /// and a parse that failed say what of.
    pub(crate) fn placed(mut self, place: &Location<'_>) -> Self {
        let add = |text: &mut String| {
            let end = text.find('\n').unwrap_or(text.len());
            text.insert_str(end, &format!(" ({}:{})", place.file(), place.line()));
        };
        match &mut self {
            Error::Timeout { waiting_for, .. } | Error::Eof { waiting_for, .. } => add(waiting_for),
            Error::Emulator { detail, .. } => add(detail),
            Error::Pty { message } | Error::Size { message } | Error::Input { message } => {
                add(message)
            }
            Error::Write { what, .. } => {
                let mut text = std::mem::take(what).into_string();
                add(&mut text);
                *what = text.into();
            }
            Error::Io(_) | Error::Spawn { .. } | Error::Parse { .. } => {}
        }
        self
    }

    /// The `TERMLENS_ARTIFACT_DIR` hook (#251): every error that carries a
    /// screen passes through here on its way out of the crate, and when the
    /// variable is set the screen is also written to that directory. The
    /// call is a no-op when it is not — the common case, and the reason
    /// the check is one environment read.
    pub(crate) fn recorded(self) -> Self {
        if let Some(screen) = self.screen() {
            artifact::write(screen);
        }
        self
    }
}

/// The `TERMLENS_ARTIFACT_DIR` hook. A CI log shows the screen a failing
/// wait embedded; this puts the same screen somewhere a step after the
/// tests can pick it up — the `report` action in this repository renders
/// each into the pull request's step summary.
pub(crate) mod artifact {
    use std::io::{self, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::Screen;

    /// The environment variable naming the directory. Unset means off.
    pub(crate) const VAR: &str = "TERMLENS_ARTIFACT_DIR";

    /// One counter per test process, so two screens from one test are two
    /// files rather than one overwritten. It is not enough alone: another
    /// process counts from 1 too, and its test may have the same name.
    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// How many taken names one screen steps past before it gives up. Each
    /// is a screen another process left in the directory, so this is far
    /// past what one directory holds from a run.
    const ATTEMPTS: usize = 1 << 16;

    /// The most bytes a file name may have where tests write: 255 on ext4
    /// and APFS, 255 UTF-16 units on NTFS. `<test>` is ASCII once
    /// sanitised, so its bytes are its units.
    const NAME_MAX: usize = 255;

    /// The longest `-<n>.screen.<ext>` there is, with the counter at its
    /// widest.
    const SUFFIX_MAX: usize = "-18446744073709551615.screen.json".len();

    /// How much of a test name too long for a file name is kept, ahead of a
    /// hash of the whole of it.
    const KEPT: usize = 200;

    // A shortened `<test>` (what is kept, `-`, 16 hex digits) fits as well.
    const _: () = assert!(KEPT + 17 + SUFFIX_MAX <= NAME_MAX);

    /// `<test>` for a thread named `name`: the name sanitised, whole while
    /// every file name it can head fits in [`NAME_MAX`], and otherwise its
    /// first [`KEPT`] bytes and a hash of the whole name as it was before it
    /// was sanitised, so names that share a beginning, or that sanitise
    /// alike, stay apart. A test path that long, from generated cases or
    /// deeply nested modules, made `<test>-<n>.screen.txt` too long to
    /// create, and its screen was lost to `ENAMETOOLONG` (#773).
    pub(super) fn file_stem(name: &str) -> String {
        let sanitised: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if sanitised.len() + SUFFIX_MAX <= NAME_MAX {
            return sanitised;
        }
        format!("{}-{:016x}", &sanitised[..KEPT], fnv1a(name.as_bytes()))
    }

    /// FNV-1a, 64 bits: one name hashes the same in every process and on
    /// every toolchain, which std's hasher does not promise.
    pub(super) fn fnv1a(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    }

    /// Write `screen` to `$TERMLENS_ARTIFACT_DIR/<test>-<n>.screen.json`
    /// (with the `serde` feature) or `.screen.txt` (the `with_styles`
    /// rendering, which `Screen::parse` reads back). `<test>` is the
    /// current thread's name, which under `cargo test` is the test's path,
    /// as [`file_stem`] makes it fit.
    /// Best effort: a directory that cannot be written is reported once on
    /// stderr, and the error the screen came from is returned regardless.
    ///
    /// A file already there is never replaced: the name is created
    /// exclusively, and a taken one moves `<n>` on. Two test binaries with a
    /// test of the same name, or two attempts at one test under a runner
    /// that retries, each count from 1 in a directory they share, and the
    /// second screen used to replace the first (#711).
    pub(crate) fn write(screen: &Screen) {
        let Some(dir) = std::env::var_os(VAR).filter(|d| !d.is_empty()) else {
            return;
        };
        let dir = PathBuf::from(dir);
        let thread = std::thread::current();
        let test = file_stem(thread.name().unwrap_or("screen"));
        let (ext, body) = render(screen);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("termlens: could not write {} ({VAR}): {e}", dir.display());
            return;
        }
        let mut path = PathBuf::new();
        for _ in 0..ATTEMPTS {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
            path = dir.join(format!("{test}-{n}.screen.{ext}"));
            let created = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            match created.and_then(|mut file| file.write_all(body.as_bytes())) {
                Ok(()) => return,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    eprintln!("termlens: could not write {} ({VAR}): {e}", path.display());
                    return;
                }
            }
        }
        eprintln!(
            "termlens: could not write {} ({VAR}): {ATTEMPTS} names in a row were taken",
            path.display()
        );
    }

    /// The file extension after `.screen.`, and the file's contents.
    #[cfg(feature = "serde")]
    fn render(screen: &Screen) -> (&'static str, String) {
        let json =
            serde_json::to_string(screen).unwrap_or_else(|_| screen.with_styles().to_string());
        ("json", json)
    }

    /// The file extension after `.screen.`, and the file's contents.
    #[cfg(not(feature = "serde"))]
    fn render(screen: &Screen) -> (&'static str, String) {
        ("txt", screen.with_styles().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{Cell, Style, TermState};

    fn tiny_screen() -> Screen {
        let mut cells = Vec::new();
        for ch in ['o', 'k'] {
            cells.push(Cell::new(ch.to_string(), Style::default(), false, false));
        }
        cells.push(Cell::new(String::new(), Style::default(), false, false));
        Screen::from_parts(3, 1, 0, 2, true, cells, TermState::default())
    }

    /// The artifact's `<test>` is the name whole while every file name it
    /// can head fits, and past that its first 200 bytes and a hash of the
    /// whole name (#773): the file name fits at any counter, and two names
    /// that share their first 200 bytes, or that sanitise alike, stay apart.
    #[test]
    fn an_artifact_name_too_long_for_a_file_name_is_cut_and_hashed() {
        use super::artifact::file_stem;

        let widest = "-18446744073709551615.screen.json".len();
        let whole = "t".repeat(255 - widest);
        assert_eq!(file_stem(&whole), whole, "a name that fits is kept whole");
        assert_eq!(file_stem("a::b c"), "a__b_c", "and sanitised as before");

        let long = |end: &str| format!("{}{end}", "nested::".repeat(40));
        let cut = file_stem(&long("case_1"));
        assert_eq!(cut.len(), 217, "{cut}");
        assert!(cut.len() + widest <= 255);
        assert!(cut.starts_with(&"nested__".repeat(25)), "{cut}");
        assert!(cut[201..].bytes().all(|b| b.is_ascii_hexdigit()), "{cut}");
        assert_ne!(cut, file_stem(&long("case_2")), "same beginning");
        assert_ne!(
            file_stem(&format!("{}::x", "y".repeat(300))),
            file_stem(&format!("{}__x", "y".repeat(300))),
            "sanitised alike"
        );
        let one_past = "t".repeat(256 - widest);
        let hash = super::artifact::fnv1a(one_past.as_bytes());
        assert_eq!(
            file_stem(&one_past),
            format!("{}-{hash:016x}", "t".repeat(200)),
            "a byte too long is cut"
        );
        // FNV-1a's own reference values, so the hash is the same anywhere.
        assert_eq!(super::artifact::fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(super::artifact::fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn timeout_display_embeds_screen_dump() {
        let err = Error::Timeout {
            waiting_for: "text \"ready\"".into(),
            timeout: Duration::from_millis(250),
            screen: tiny_screen(),
        };
        let msg = err.to_string();
        assert!(msg.contains("timed out after 250ms"), "{msg}");
        assert!(msg.contains("--- screen at timeout ---"), "{msg}");
        assert!(msg.contains("size: 3x1  cursor: 0,2"), "{msg}");
        assert!(msg.contains("\nok"), "{msg}");
        assert_eq!(err.screen().unwrap().size(), (3, 1));
    }
}
