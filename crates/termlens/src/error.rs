//! Error types. The prime directive: when a wait fails in CI, the log must
//! show what the terminal actually looked like — so timeout/EOF errors embed
//! a full [`Screen`] snapshot and render it in their `Display` output.
//!
//! The same screens reach a directory when `TERMLENS_ARTIFACT_DIR` is set
//! (#251), so a step after the tests can render them into the pull request
//! rather than leaving them in the log; see [`Error`].

use std::panic::Location;
use std::time::Duration;

use crate::screen::Printed;
use crate::Screen;

/// What a test returns, so that it can use `?`: `fn my_test() -> termlens::Result<()>`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What went wrong. The message says what the test waited for or sent, and shows the screen.
///
/// # What a failed test prints
///
/// Let the test return [`termlens::Result`](crate::Result) and use `?`. When it fails, it
/// prints the message and, below it, the screen:
///
/// ```text
/// Error: timed out after 1s: the condition of `wait_until` never became true (tests/screen.rs:9)
/// --- screen at timeout ---
/// size: 40x2  cursor: 0,22
/// What is your name? Ada
///
/// ```
///
/// The first line ends with the file and the line of the call. Is the call in a function of
/// your own? Mark that function `#[track_caller]`. Then it is the line that called it.
///
/// Has the screen colours or a highlighted row? They are listed below its text, as
/// [`with_styles`](Screen::with_styles) writes them.
///
/// ["When a test fails"](https://github.com/vyncint/termlens/blob/v0.12.0/docs/WHEN-A-TEST-FAILS.md)
/// has every message, what it means and what to do. The lines from `size:` on are a
/// [saved screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md).
///
/// # `TERMLENS_ARTIFACT_DIR`
///
/// Set this environment variable to a folder, and each error that shows a screen also writes
/// it there, as a file `<test>-<n>.screen.txt`. With the `serde` feature it is a
/// `<test>-<n>.screen.json`. The
/// [`report` action](https://github.com/vyncint/termlens/blob/v0.12.0/.github/actions/report/README.md)
/// draws them on the page of a run on GitHub.
///
/// - Give the whole path. A relative one starts in the folder of each package, because that
///   is where `cargo test` starts the tests.
/// - An error that a test expects is written too. So set it only where you want to see the
///   failures.
/// - A file that is there is never replaced: `<n>` goes on counting.
///
/// # Match an error
///
/// Write `..` in the pattern. A later version can add a field, and the test still compiles:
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
    /// The time was up, and the condition was still not true. The screen shows what was there
    /// instead.
    #[error("{}\n{}", timed_out(.timeout, .waiting_for), under("screen at timeout", .screen))]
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

    /// The program ended or closed its terminal, and the condition was still not true. Waiting
    /// longer would not help, so the wait fails at once.
    ///
    /// The first line says how the program ended, for example `exit code 3`, or that it is still
    /// running without a terminal. [`wait_exit`](crate::Terminal::wait_exit) returns the status
    /// afterwards too.
    #[error("{}\n{}", terminal_closed(.waiting_for), under("final screen", .screen))]
    #[non_exhaustive]
    Eof {
        /// Human description of what was awaited, and on its first line what
        /// became of the program, and the file and line of the wait.
        waiting_for: String,
        /// The final screen contents.
        screen: Screen,
    },

    /// The program could not be started. Mostly it is not there, or its folder is missing.
    #[error("failed to spawn `{command}`: {reason}")]
    #[non_exhaustive]
    Spawn {
        /// The command line that failed to spawn.
        command: String,
        /// The underlying PTY/OS error.
        reason: String,
    },

    /// The system refused to open a terminal, or to change its size.
    #[error("PTY error: {message}")]
    #[non_exhaustive]
    Pty {
        /// What failed, and what the OS said.
        message: String,
    },

    /// The system refused something else, for example to say how the program ended.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    /// A size that is not between 2 and 1000. Nothing was started or changed.
    #[error("invalid terminal size: {message}")]
    #[non_exhaustive]
    Size {
        /// The size asked for, and the limit it breaks.
        message: String,
    },

    /// termlens itself failed while it read the output. That is a fault of termlens, so please
    /// [report it](https://github.com/vyncint/termlens/issues/new/choose).
    ///
    /// The screen stands still from then on, and every wait fails with this error. The screen
    /// shown here is the last one that the test had looked at, so it can be a little older than
    /// the output.
    #[error(
        "the terminal emulator failed and the screen stopped advancing: {detail}\n{}",
        under("last screen before the failure", .screen)
    )]
    #[non_exhaustive]
    Emulator {
        /// The panic message from the emulator, and on its first line the file
        /// and line of the call that met it.
        detail: String,
        /// The last screen taken before the emulator failed.
        screen: Screen,
    },

    /// The program cannot take this: a click while it has not asked for the mouse, a position
    /// outside the screen, a signal after it has ended. A real terminal would send nothing
    /// either, so nothing was sent.
    #[error("input not receivable: {message}")]
    #[non_exhaustive]
    Input {
        /// What was sent, and why the child cannot receive it.
        message: String,
    },

    /// A text is not a [saved
    /// screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md), so
    /// [`Screen::parse`] cannot read it.
    #[error("could not parse a saved screen: {}", in_line(.line, .message))]
    #[non_exhaustive]
    Parse {
        /// What is wrong there, and mostly what was expected.
        message: String,
        /// The line of the text it is about, the first being 1. `None` where
        /// there is no line to name: for an empty text.
        line: Option<usize>,
    },

    /// The program did not take what was sent. It has ended, or it does not read its input, or it
    /// reads too slowly. The message says which. On Windows the last two look the same.
    ///
    /// Don't send it once more. What was not read stays in the queue, and the program gets it if
    /// it reads again. Only after the program has ended nobody reads it.
    #[error("failed to send {what}\n{}", under("screen at the failed write", .screen))]
    #[non_exhaustive]
    Write {
        /// What was being sent, which command it was going to, why the write
        /// failed, and the file and line of the call.
        what: Box<str>,
        /// The screen when the write failed.
        screen: Screen,
    },
}

/// The same readable message as [`Display`](std::fmt::Display) writes. A test that fails prints
/// this form: one that ends in `?`, and one that calls `unwrap()` or `expect()`.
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

/// What stands below the first line: the screen, and above it which one it is.
fn under(which: &str, screen: &Screen) -> String {
    let printed = Printed::new(screen);
    let left_out = printed.left_out().map_or_else(String::new, |stretches| {
        format!(", without its {stretches} stretches of colours and styles")
    });
    format!("--- {which}{left_out} ---\n{printed}")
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
