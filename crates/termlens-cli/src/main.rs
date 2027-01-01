//! `termlens` — the harness at a shell prompt (#255): `inspect` runs a
//! program in a PTY and prints its screen, `diff` compares two saved
//! screens cell by cell, `render` turns one into SVG, HTML, ANSI, the text
//! format or JSON.
//!
//! A saved screen is the snapshot text format of `docs/DESIGN.md` §3 — an
//! insta `.snap` with or without its header, the block a wait error prints,
//! a `TERMLENS_ARTIFACT_DIR` file — or the JSON the crate's `serde` feature
//! writes. `Screen::parse` reads the first back; this binary only decides
//! which of the two a file is. `diff` and `render` take `-` for standard
//! input, and `render --out PATH` writes there instead of to stdout.
//!
//! Exit codes: 0 done; `diff` exits 1 when the screens differ, and `inspect`
//! when a text it was told to wait for never came or a key could not be
//! sent; 2 means the command itself could not run — bad arguments, an
//! unreadable file, a program that could not be spawned. `inspect` is a
//! viewer, not a gate: the program's own exit status is reported on stderr
//! under the screen, not propagated — and the screen alone goes to stdout,
//! so `inspect … > file` is a saved screen `diff` and `render` read back
//! (#340).

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use termlens::{Chord, Key, Screen, ScreenDiff, Terminal};

const USAGE: &str = "\
termlens runs a terminal program and shows its screen.

Usage:
  termlens inspect [options] <program> [args]   run a program, print its screen
  termlens diff <before> <after>                what changed between two screens
  termlens render --svg [--out PATH] <screen>   a saved screen as a picture
                  (or --html, --ansi, --text, --json)
  termlens --version                            print the version

Examples:
  termlens inspect htop
  termlens inspect --size 120x40 python3 app.py > before.txt
  termlens diff before.txt after.txt
  termlens render --svg --out app.svg before.txt

A screen is a file that `inspect` wrote, an insta .snap file, or - for
standard input. `inspect` shows the program as it looks after its start.

Exit code: 0 done, 2 termlens could not do it, 1 `diff` found a difference, or
a text that `inspect` waited for never came.

All options: termlens inspect --help (or diff, or render)
Guide: https://github.com/vyncint/termlens/tree/main/crates/termlens-cli";

const INSPECT_USAGE: &str = "\
Runs a program, waits until it has drawn its screen, and prints that screen.

Usage: termlens inspect [options] <program> [args]
Example: termlens inspect --size 100x30 --wait Ready --press Down ./app --demo

  --size COLSxROWS    size of the window (80x24)
  --wait TEXT         first wait until TEXT is on the screen
  --press KEY         press a key: j, Enter, Esc, Space, Up, F5, Ctrl-c, Alt-x
  --type TEXT         type TEXT, without Enter
  --ansi              in colour, to see what is selected (on a terminal)
  --idle MILLIS       quiet time after which the screen counts as drawn (300)
  --timeout SECONDS   the longest that each wait takes (5)
  --cwd DIR           run it in this folder
  --env KEY=VALUE     set a variable; can be repeated
  --inherit-env       hand on all your variables (without it: only PATH)
  --                  end of the options
A value can be attached with `=`, as in --size=100x30. --wait, --press and
--type can be repeated, and are done in the order in which they are written.

The screen goes to standard output, all else to standard error. In a file or a
pipe, a list of colours and styles follows below it, for `diff` and `render`.
Exit code: 0 the screen was printed, 1 a --wait, --press or --type failed.
Exit code 2 means inspect itself could not run, for example bad arguments.";

const DIFF_USAGE: &str = "\
Prints what changed between two saved screens: the changed rows side by side,
and changes of size, cursor, colours and styles.

Usage: termlens diff [--color WHEN] [--] <before> <after>
Example: termlens diff before.txt after.txt

  --color WHEN    auto (the default), always or never
  --              end of the options

Either screen can be `-`, standard input, but not both: it is read once.
In a terminal the changed cells are red (before) and green (after), unless
NO_COLOR is set. A value can be attached with `=`, as in --color=never.
A file in the text format larger than 1 GiB is refused; JSON has no limit.

Exit code: 0 the two are the same picture, 1 they differ.
Exit code 2 means diff itself could not run: bad arguments, or a file that is
missing or not a saved screen.";

const RENDER_USAGE: &str = "\
Turns a saved screen into a picture or another format.

Usage: termlens render --svg|--html|--ansi|--text|--json [--out PATH] <screen>
Example: termlens render --svg --out app.svg before.txt

  --svg           an SVG picture
  --html          an HTML fragment
  --ansi          in colour, for a terminal
  --text          the text format, with its list of colours and styles
  --json          the JSON document of the crate's `serde` feature
  --out PATH      write there instead of to standard output
  --              end of the options

<screen> can be `-`, standard input. A value can be attached with `=`, as in
--out=screen.svg. --out creates nothing when the render fails, and a write
that fails leaves a file already at PATH as it was.
A file in the text format larger than 1 GiB is refused; JSON has no limit.

Exit code: 0 the screen was rendered.
Exit code 2 means render itself could not run: bad arguments, a file that is
missing or not a saved screen, or an --out path that cannot be written.";

/// Where a rendering goes, so a reader that closed early (`termlens … |
/// head`) is a clean exit rather than a panic on a broken pipe.
fn print(out: &str) -> ExitCode {
    emit(|stdout| stdout.write_all(out.as_bytes()))
}

/// [`print`] for a rendering made as it is written: `write` writes it to
/// stdout through a buffer, so none is held whole first. A screen's JSON
/// grows with its history past any bound (#777), and `to_string_pretty`
/// then `format!` held it twice and more: `render --json` of a 1.25 GiB
/// screen needed some 3.6 times its output, and aborted under a cap that
/// read the screen.
fn emit(write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> ExitCode {
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    match write(&mut stdout).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => fail(&format!("writing the output failed: {e}")),
    }
}

/// One diagnostic shape for every failure of the tool itself.
fn fail(message: &str) -> ExitCode {
    // An error may quote a file's content, and an escape sequence in there
    // would drive the terminal this is printed on (#582). The line breaks
    // are the message's own: `shown` has taken them out of a file's name.
    let message = spelled(message, |c| c.is_control() && c != '\n');
    // Best effort: a closed or full stderr loses the message, not the
    // exit code (#594).
    let _ = report(&format!("termlens: {message}"));
    ExitCode::from(2)
}

/// A file's name as a message gives it. A line break in one would start a
/// line of its own, which reads like another message.
fn shown(name: &str) -> Cow<'_, str> {
    spelled(name, char::is_control)
}

/// `text` with each character that `is` picks written out, as `\u{1b}`.
fn spelled(text: &str, is: impl Fn(char) -> bool) -> Cow<'_, str> {
    if !text.contains(&is) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Write one line to stderr. `eprintln!` panics when the write fails — a
/// stderr piped into `true` or redirected to `/dev/full` — and a panic is
/// exit 101, a code this CLI does not promise (#594). The caller decides
/// whether a lost line matters.
fn report(line: &str) -> io::Result<()> {
    let mut stderr = io::stderr().lock();
    writeln!(stderr, "{line}").and_then(|()| stderr.flush())
}

/// The usage text on stderr and exit code 2, for a command line that is
/// missing what it needs.
fn usage_error(usage: &str) -> ExitCode {
    let _ = report(usage);
    ExitCode::from(2)
}

/// termlens's own options and operands, which must be UTF-8. Only the
/// program `inspect` runs and its arguments may be anything the OS allows,
/// and those never pass through here (#594).
fn utf8(arg: OsString) -> Result<String, String> {
    arg.into_string()
        .map_err(|arg| format!("{arg:?} is not valid UTF-8; termlens's own arguments must be"))
}

/// `program`, when it looks like a whole command line that was quoted into one
/// word: it names no file, and its first word names a program (#1024).
fn quoted_command(program: &str) -> Option<&str> {
    let (first, _) = program.trim().split_once(char::is_whitespace)?;
    let exists = |path: &Path| path.is_file();
    let with_suffix = format!("{first}{}", std::env::consts::EXE_SUFFIX);
    let found = if first.contains(std::path::MAIN_SEPARATOR) || first.contains('/') {
        exists(Path::new(first))
    } else {
        std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path)
                .any(|dir| exists(&dir.join(first)) || exists(&dir.join(&with_suffix)))
        })
    };
    (found && !exists(Path::new(program))).then(|| program.trim())
}

/// The one-line string every `--version` flag prints.
fn version() -> String {
    format!("termlens {}\n", env!("CARGO_PKG_VERSION"))
}

fn main() -> ExitCode {
    // `args_os`, not `args`, which panics on an argument that is not UTF-8
    // (#594): `inspect` passes the program's arguments through untouched,
    // and everything else is checked and refused with exit code 2.
    let mut args = std::env::args_os().skip(1);
    let Some(command) = args.next() else {
        return usage_error(USAGE);
    };
    let command = match utf8(command) {
        Ok(command) => command,
        Err(e) => return fail(&e),
    };
    let rest: Vec<OsString> = args.collect();
    if command == "inspect" {
        return inspect(rest);
    }
    let rest = match rest.into_iter().map(utf8).collect::<Result<Vec<_>, _>>() {
        Ok(rest) => rest,
        Err(e) => return fail(&e),
    };
    match command.as_str() {
        "-h" | "--help" => print(&format!("{USAGE}\n")),
        "--version" => print(&version()),
        "diff" => diff(&rest),
        "render" => render(&rest),
        // A leading `-` is a flag, not a command name. Calling `--verbose`
        // an unknown command sent people to the subcommand list for the
        // two guesses this CLI does not have (#475). A bare `-` is not a
        // flag anywhere in this CLI — every subcommand reads it as standard
        // input — so it stays an unknown command.
        other if other.starts_with('-') && other != STDIN => {
            fail(&format!("unknown option {other:?} (try --help)"))
        }
        other => fail(&format!("unknown command {other:?} (try --help)")),
    }
}

// ---------------------------------------------------------------- saved screens

/// Read a saved screen: an insta `.snap` (its `---` header dropped), the
/// text format (an `inspect` trailer from before 0.11 dropped), or JSON.
///
/// The two decorations this skips are the two termlens itself writes
/// around a screen, and `Screen::parse` accepts neither — the library
/// reads the format, the tool knows its own wrappers (`docs/DESIGN.md` §3).
///
/// `-` is standard input, the universal convention (#317): a saved screen
/// most often arrives on a pipe, out of a CI log or from the tool that made
/// it a moment earlier. Only the reading changes; the parser already took a
/// `&str` rather than a path.
fn load(path: &str) -> Result<Screen, String> {
    read(open(path, MAX_INPUT)?, MAX_INPUT)
}

/// An operand that has been opened and measured and not yet read: the
/// first half of [`load`]. The halves are apart so that `diff` can learn
/// that one operand will never be read before it waits on the other (#715).
struct Source<'a> {
    /// What a diagnostic calls it.
    name: Cow<'a, str>,
    input: Box<dyn Read + 'a>,
    /// A regular file's length; 0 for standard input, a pipe or a device
    /// (`/dev/zero`), which are bounded by the read itself.
    len: usize,
    /// A regular file's first bytes, read by [`open`]; anything else's are
    /// read by [`read`].
    head: Option<Head>,
}

/// The refusal of a text-format input past `limit` ([`MAX_INPUT`] outside
/// the tests), for an operand named `name`.
fn too_large(name: &str, limit: usize, as_utf8: &str) -> String {
    format!(
        "{name}: larger than {}{as_utf8}, which no screen in the text format is",
        size(limit)
    )
}

/// A limit in the unit [`too_large`] names it in.
fn size(limit: usize) -> String {
    if limit % (1 << 30) == 0 {
        format!("{} GiB", limit >> 30)
    } else {
        format!("{limit} bytes")
    }
}

/// Open the operand at `path` and find what can be known of it before the
/// read: that it is there, that it is not a directory, how long it is, and,
/// for a regular file, whether it is JSON, which no length bounds (#777).
fn open(path: &str, limit: usize) -> Result<Source<'_>, String> {
    if path == STDIN {
        return Ok(Source {
            name: STDIN_NAME.into(),
            input: Box::new(io::stdin().lock()),
            len: 0,
            head: None,
        });
    }
    let name = shown(path);
    let mut file = std::fs::File::open(path).map_err(|e| format!("{name}: {e}"))?;
    let (len, head) = match file.metadata() {
        // A regular file's head is read here: the read waits on nobody, and
        // it says whether the length is a bound. A text-format file past the
        // bound is then refused before the rest is read, and one inside it
        // is read into a buffer of its own size.
        Ok(meta) if meta.is_file() => {
            let head = Head::read(&mut file).map_err(|e| format!("{name}: {e}"))?;
            (meta.len(), Some(head))
        }
        // A directory opens like a file on Unix and refuses its first read.
        // That read waits on nobody, so it is made here and the error is the
        // operating system's own, the one `render --text /` has always
        // printed. Where a directory can be read, it is no screen either way.
        Ok(meta) if meta.is_dir() => match (&file).read(&mut [0; 1]) {
            Ok(_) => (0, None),
            Err(e) => return Err(format!("{name}: {e}")),
        },
        _ => (0, None),
    };
    if len > limit as u64 && head.as_ref().is_some_and(|head| head.json().is_none()) {
        return Err(too_large(&name, limit, ""));
    }
    Ok(Source {
        name,
        input: Box::new(file),
        len: usize::try_from(len).unwrap_or(usize::MAX),
        head,
    })
}

/// Read an opened operand to its end and parse it: the second half of
/// [`load`]. JSON is parsed as it is read; the text format is read whole,
/// to at most `limit` bytes ([`MAX_INPUT`] outside the tests).
fn read(source: Source<'_>, limit: usize) -> Result<Screen, String> {
    let Source {
        name,
        mut input,
        len,
        head,
    } = source;
    let name = name.as_ref();
    let head = match head {
        Some(head) => head,
        None => Head::read(&mut input).map_err(|e| format!("{name}: {e}"))?,
    };
    if let Some((encoding, skip)) = head.json() {
        return read_json(name, head.bytes, encoding, skip, input);
    }
    let raw = read_bounded(io::Cursor::new(head.bytes).chain(input), len, limit);
    let Some(raw) = raw.map_err(|e| format!("{name}: {e}"))? else {
        return Err(too_large(name, limit, ""));
    };
    let text = decode(raw, limit).map_err(|e| match e {
        // The words `read_to_string` used, which this read replaced.
        NotText::Utf8 => format!("{name}: stream did not contain valid UTF-8"),
        NotText::Utf16 => format!("{name}: stream did not contain valid UTF-16"),
        NotText::Utf32 => format!(
            "{name}: the byte-order mark says UTF-32, which termlens does not read \
             (it reads UTF-8 and UTF-16)"
        ),
        NotText::TooLarge => too_large(name, limit, " as UTF-8"),
        // As a refused reservation reads when the bytes are read.
        NotText::Memory => format!("{name}: {}", io::Error::from(io::ErrorKind::OutOfMemory)),
    })?;
    // A byte-order mark says how the file was encoded and is no part of the
    // screen. Left in, it made the header's first word `\u{feff}size:` and
    // hid the `{` that tells JSON from the text format (#716).
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    // A checkout on Windows may have given the file CRLF endings; the
    // formats are line-based and neither cares. Only copied when there is
    // one, since the input may be hundreds of megabytes.
    let text = if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    };
    let body = strip_insta_header(&text).trim_start_matches('\n');
    let above = lines(text[..text.len() - body.len()].as_bytes());
    if body.trim_start().starts_with('{') {
        return parse_json(name, above, body.as_bytes());
    }
    Screen::parse(strip_inspect_trailer(body))
        .map_err(|e| format!("{name}: {}", at_line_of_the_file(e, above)))
}

/// The lines that end in `text`, the part of a file before the screen.
fn lines(text: &[u8]) -> usize {
    text.iter().filter(|&&byte| byte == b'\n').count()
}

/// `Screen::parse`'s error for a screen that `above` lines of its file come
/// before, with the number of the line that the message begins with counted
/// from the top of the file (#941). The one message without a number, for a
/// screen of no lines, stays as it is.
fn at_line_of_the_file(error: termlens::Error, above: usize) -> termlens::Error {
    let termlens::Error::Parse(message) = &error else {
        return error;
    };
    let numbered = message
        .strip_prefix("line ")
        .and_then(|message| message.split_once(':'))
        .and_then(|(number, what)| Some((number.parse::<usize>().ok()?, what)));
    match numbered {
        Some((number, what)) => {
            termlens::Error::Parse(format!("line {}:{what}", number.saturating_add(above)))
        }
        None => error,
    }
}

/// Why an input's bytes are not text.
#[derive(Debug, PartialEq, Eq)]
enum NotText {
    /// Not UTF-8, with no UTF-16 byte-order mark in front.
    Utf8,
    /// A UTF-16 byte-order mark, then half a code unit or a lone surrogate.
    Utf16,
    /// A UTF-32 byte-order mark (#784).
    Utf32,
    /// UTF-16 inside the bound as bytes and past it as UTF-8.
    TooLarge,
    /// The allocator refused the room the text needs.
    Memory,
}

/// The text of an input's bytes: UTF-8, or UTF-16 behind its byte-order
/// mark, in either byte order (#716). Windows PowerShell 5.1 re-encodes
/// what a program prints, so `termlens inspect app > a.snap` there writes
/// UTF-16LE with a mark, and the CLI could not read back its own output
/// from the default Windows shell. The mark stays at the head of the text
/// for the caller to strip, as a UTF-8 file's own mark does.
///
/// Nothing is read as UTF-16 without the mark: `FF` is in no UTF-8 text,
/// so the mark cannot be mistaken, and anything else would be a guess.
///
/// UTF-16 grows by half when its characters are three bytes of UTF-8, so
/// the bound on the bytes read is not a bound on the text. The text is
/// measured before any room is reserved for it and refused past `limit`
/// ([`MAX_INPUT`] outside the tests), and the room is the measured size,
/// reserved fallibly: a refusal is an error to report, as in
/// [`read_bounded`].
fn decode(raw: Vec<u8>, limit: usize) -> Result<String, NotText> {
    let big_endian = match encoding(&raw) {
        Encoding::Utf8 => return String::from_utf8(raw).map_err(|_| NotText::Utf8),
        Encoding::Utf16 { big_endian } => big_endian,
        Encoding::Utf32 => return Err(NotText::Utf32),
    };
    if raw.len() % 2 != 0 {
        return Err(NotText::Utf16);
    }
    let units = || {
        raw.chunks_exact(2).map(|unit| {
            let unit = [unit[0], unit[1]];
            if big_endian {
                u16::from_be_bytes(unit)
            } else {
                u16::from_le_bytes(unit)
            }
        })
    };
    let mut len = 0;
    for decoded in char::decode_utf16(units()) {
        len += decoded.map_err(|_| NotText::Utf16)?.len_utf8();
        if len > limit {
            return Err(NotText::TooLarge);
        }
    }
    let mut text = String::new();
    text.try_reserve_exact(len).map_err(|_| NotText::Memory)?;
    // Every unit decoded in the pass above, so nothing is replaced here.
    text.extend(char::decode_utf16(units()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
    Ok(text)
}

/// How an input's bytes are text, by the byte-order mark in front (#716).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16 {
        big_endian: bool,
    },
    /// Not read, and named in the refusal (#784).
    Utf32,
}

/// The encoding the first bytes of an input name: UTF-16 behind its mark,
/// in either byte order, UTF-32 behind its own, and UTF-8 otherwise.
///
/// UTF-32 is what PowerShell's `Out-File -Encoding utf32` writes. Its
/// little-endian mark, `FF FE 00 00`, begins with UTF-16LE's, so it is
/// looked for first; read as UTF-16 it was a header full of NULs. A
/// UTF-16 file cannot begin that way, since no saved screen begins with
/// U+0000.
fn encoding(bytes: &[u8]) -> Encoding {
    if let Some([0xff, 0xfe, 0, 0] | [0, 0, 0xfe, 0xff]) = bytes.get(..4) {
        return Encoding::Utf32;
    }
    match bytes.get(..2) {
        Some([0xff, 0xfe]) => Encoding::Utf16 { big_endian: false },
        Some([0xfe, 0xff]) => Encoding::Utf16 { big_endian: true },
        _ => Encoding::Utf8,
    }
}

/// How much of an input is read before the rest to tell JSON from the text
/// format. What comes before a document — a byte-order mark, an insta
/// header, whitespace — is a few hundred bytes in anything termlens, insta
/// or a shell writes; an input this cannot decide is read the way the text
/// format is.
const HEAD: usize = 64 * 1024;

/// The first bytes of an input, read to tell JSON from the text format.
struct Head {
    bytes: Vec<u8>,
    /// The input ended inside them.
    ended: bool,
}

impl Head {
    fn read(input: &mut impl Read) -> io::Result<Head> {
        let mut bytes = Vec::new();
        input.take(HEAD as u64).read_to_end(&mut bytes)?;
        Ok(Head {
            ended: bytes.len() < HEAD,
            bytes,
        })
    }

    /// Where the JSON document begins, when the input is one: its encoding,
    /// and how many bytes of its text as UTF-8 come before the document.
    /// `None` for the text format, and for a head that cannot say, which is
    /// read as the text format is — whole and bounded — and still parsed as
    /// JSON if it turns out to be ([`read`]).
    fn json(&self) -> Option<(Encoding, usize)> {
        let encoding = encoding(&self.bytes);
        let (text, whole) = match encoding {
            // A head that stops inside a character, or at a byte that is
            // not UTF-8, is read as far as it decodes.
            Encoding::Utf8 => match std::str::from_utf8(&self.bytes) {
                Ok(text) => (Cow::Borrowed(text), self.ended),
                Err(e) => (
                    Cow::Borrowed(std::str::from_utf8(&self.bytes[..e.valid_up_to()]).ok()?),
                    false,
                ),
            },
            // Read as the text format is, where it is refused by name.
            Encoding::Utf32 => return None,
            Encoding::Utf16 { big_endian } => {
                let units = self.bytes.chunks_exact(2).map(|unit| {
                    let unit = [unit[0], unit[1]];
                    if big_endian {
                        u16::from_be_bytes(unit)
                    } else {
                        u16::from_le_bytes(unit)
                    }
                });
                let mut text = String::new();
                let mut whole = self.ended && self.bytes.len() % 2 == 0;
                for decoded in char::decode_utf16(units) {
                    let Ok(ch) = decoded else {
                        whole = false;
                        break;
                    };
                    text.push(ch);
                }
                (Cow::Owned(text), whole)
            }
        };
        json_body(&text, whole).map(|skip| (encoding, skip))
    }
}

/// The byte at which [`read`] hands a JSON document in `text` to the parser
/// — past a byte-order mark, an insta header and the newlines after them,
/// as the text format's reading strips them — when what follows is JSON.
/// `text` is the head of a decoded input, the whole of it when `whole`; a
/// head that ends before the answer is known is `None`.
///
/// The rules are the text reading's, kept apart from it so that JSON is
/// recognised from a head: the header found as `strip_insta_header` finds it
/// once CRLF is LF, and the document wherever the body begins with `{`
/// after Unicode whitespace (#786). What whitespace the parser is handed is
/// its to judge, as it was: CRLF is whitespace to JSON, and a no-break space
/// is still refused.
fn json_body(text: &str, whole: bool) -> Option<usize> {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Some(header) = rest
        .strip_prefix("---\n")
        .or_else(|| rest.strip_prefix("---\r\n"))
    {
        let close = header.match_indices("\n---").find_map(|(at, _)| {
            let after = &header[at + 4..];
            after
                .strip_prefix('\n')
                .or_else(|| after.strip_prefix("\r\n"))
        });
        match close {
            Some(body) => rest = body,
            // A header that never closes is no header; the text reading
            // keeps it as content.
            None if whole => {}
            None => return None,
        }
    }
    let body = rest.trim_start_matches('\n');
    let first = body.trim_start();
    if first.is_empty() && !whole {
        return None;
    }
    first.starts_with('{').then_some(text.len() - body.len())
}

/// Parse a JSON saved screen as it is read (#777): `head`, the first bytes
/// read, then `rest`, after the `skip` bytes of text before the document.
///
/// Nothing holds the input: the parser takes it a buffer at a time, its
/// strings and its nesting are bounded ([`JsonText`]), and the screen it
/// builds is bounded by what the file declares (#713, #778). So no length
/// is refused, which is what reads back the JSON termlens writes at any
/// length — history and images grow without a bound of their own.
fn read_json(
    name: &str,
    head: Vec<u8>,
    encoding: Encoding,
    skip: usize,
    rest: impl Read,
) -> Result<Screen, String> {
    let input = io::Cursor::new(head).chain(rest);
    let mut text: Box<dyn Read + '_> = match encoding {
        Encoding::Utf8 | Encoding::Utf32 => Box::new(Utf8Text::new(input)),
        Encoding::Utf16 { big_endian } => Box::new(Utf16Text::new(input, big_endian)),
    };
    let mut above = Vec::new();
    text.by_ref()
        .take(skip as u64)
        .read_to_end(&mut above)
        .map_err(|e| format!("{name}: {e}"))?;
    parse_json(name, lines(&above), JsonText::new(text))
}

/// Parse a JSON saved screen that `above` lines of its file come before.
///
/// The parser is given an empty line for each of them. It skips those and
/// counts them, so the line that an error names is the file's own (#941).
fn parse_json(name: &str, above: usize, document: impl Read) -> Result<Screen, String> {
    let above = io::repeat(b'\n').take(above as u64);
    let document = io::BufReader::with_capacity(HEAD, above.chain(document));
    serde_json::from_reader(document).map_err(|e| {
        if e.is_io() {
            format!("{name}: {e}")
        } else {
            format!("{name}: not a termlens Screen: {e}")
        }
    })
}

/// The longest string [`JsonText`] passes: 1 MiB. The longest a saved
/// screen holds is a title, a clipboard or a link's address, each at most
/// the 64 KiB a terminal keeps of an OSC string, six times that escaped; a
/// row of history is at most 22,000 bytes (#778).
const MAX_STRING: usize = 1 << 20;

/// The deepest [`JsonText`] passes: `serde_json`'s own limit for what it
/// builds. A saved screen nests seven deep.
const MAX_DEPTH: usize = 128;

/// A JSON document on its way to the parser, held to strings of at most
/// [`MAX_STRING`] bytes and nesting of at most [`MAX_DEPTH`] (#777).
///
/// `serde_json` gathers a string whole before handing it on, and keeps a
/// byte for each array or object it skips inside a field it does not know,
/// so an endless string or an endless `[[[[` grew its buffers as an endless
/// file grew the reader's before #653. Counting them as they pass bounds
/// those buffers by a constant, whatever the length of the input.
struct JsonText<R> {
    inner: R,
    in_string: bool,
    escaped: bool,
    run: usize,
    depth: usize,
}

impl<R> JsonText<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            in_string: false,
            escaped: false,
            run: 0,
            depth: 0,
        }
    }

    fn refuse(what: String) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, what)
    }
}

impl<R: Read> Read for JsonText<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        for &byte in &buf[..read] {
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if byte == b'\\' {
                    self.escaped = true;
                } else if byte == b'"' {
                    self.in_string = false;
                    continue;
                }
                self.run += 1;
                if self.run > MAX_STRING {
                    return Err(Self::refuse(format!(
                        "a string in the JSON runs past {} MiB, longer than any a saved screen holds",
                        MAX_STRING >> 20
                    )));
                }
                continue;
            }
            match byte {
                b'"' => {
                    self.in_string = true;
                    self.run = 0;
                }
                b'[' | b'{' => {
                    self.depth += 1;
                    if self.depth > MAX_DEPTH {
                        return Err(Self::refuse(format!(
                            "the JSON nests deeper than {MAX_DEPTH}, which no saved screen does"
                        )));
                    }
                }
                b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
        }
        Ok(read)
    }
}

/// UTF-8 checked as it streams to the parser, a buffer at a time, and
/// refused in the words [`decode`]'s refusal is reported in, as every input
/// was before JSON streamed (#777). serde_json checks only what it reads as
/// a string, and names what is not UTF-8 there "invalid unicode code
/// point", after which the CLI called the input "not a termlens Screen";
/// a byte after the document it calls "trailing characters". A saved
/// screen in a code page — Windows PowerShell's `Set-Content` writes ANSI,
/// so `é` is the byte `E9` — is told apart as text is, by its encoding.
struct Utf8Text<R> {
    inner: R,
    /// The start of a character the last read ended inside: at most three
    /// bytes, handed on with the bytes that finish it.
    carry: [u8; 3],
    carried: usize,
    /// Checked text not yet handed out, and how much of it has been.
    out: Vec<u8>,
    at: usize,
}

impl<R: Read> Utf8Text<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            carry: [0; 3],
            carried: 0,
            out: Vec::new(),
            at: 0,
        }
    }

    fn invalid() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    }

    /// Read and check the next bytes of `inner` into `out`; `false` at its
    /// end.
    fn fill(&mut self) -> io::Result<bool> {
        let mut raw = [0; 8 * 1024];
        let mut have = self.carried;
        raw[..have].copy_from_slice(&self.carry[..have]);
        loop {
            let read = loop {
                match self.inner.read(&mut raw[have..]) {
                    Ok(read) => break read,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            };
            if read == 0 {
                // The input ended inside a character.
                return if have > 0 {
                    Err(Self::invalid())
                } else {
                    Ok(false)
                };
            }
            have += read;
            let valid = match std::str::from_utf8(&raw[..have]) {
                Ok(_) => have,
                // A character the read split: the rest is in the next one.
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                Err(_) => return Err(Self::invalid()),
            };
            if valid == 0 {
                continue;
            }
            self.carried = have - valid;
            self.carry[..self.carried].copy_from_slice(&raw[valid..have]);
            self.out.clear();
            self.out.extend_from_slice(&raw[..valid]);
            self.at = 0;
            return Ok(true);
        }
    }
}

impl<R: Read> Read for Utf8Text<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() {
            if !self.fill()? {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.out.len() - self.at);
        buf[..n].copy_from_slice(&self.out[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// UTF-16 behind its byte-order mark read as UTF-8 (#716), a buffer at a
/// time, so a JSON saved screen a Windows shell re-encoded streams as the
/// UTF-8 one does. Half a code unit or a lone surrogate is an error, in the
/// words [`decode`]'s refusal is reported in.
struct Utf16Text<R> {
    inner: R,
    big_endian: bool,
    /// A byte of a code unit the last read split.
    odd: Option<u8>,
    /// A high surrogate waiting for its low half.
    high: Option<u16>,
    /// Decoded text not yet handed out, and how much of it has been.
    out: Vec<u8>,
    at: usize,
}

impl<R: Read> Utf16Text<R> {
    fn new(inner: R, big_endian: bool) -> Self {
        Self {
            inner,
            big_endian,
            odd: None,
            high: None,
            out: Vec::new(),
            at: 0,
        }
    }

    fn invalid() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-16",
        )
    }

    /// Decode the next bytes of `inner` into `out`; `false` at its end.
    fn fill(&mut self) -> io::Result<bool> {
        let mut raw = [0; 8 * 1024];
        let mut have = 0;
        if let Some(byte) = self.odd.take() {
            raw[0] = byte;
            have = 1;
        }
        let read = loop {
            match self.inner.read(&mut raw[have..]) {
                Ok(read) => break read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        };
        if read == 0 {
            return if have > 0 || self.high.is_some() {
                Err(Self::invalid())
            } else {
                Ok(false)
            };
        }
        have += read;
        if have % 2 == 1 {
            have -= 1;
            self.odd = Some(raw[have]);
        }
        self.out.clear();
        self.at = 0;
        for unit in raw[..have].chunks_exact(2) {
            let unit = [unit[0], unit[1]];
            let unit = if self.big_endian {
                u16::from_be_bytes(unit)
            } else {
                u16::from_le_bytes(unit)
            };
            let ch = match (self.high.take(), unit) {
                (None, 0xd800..=0xdbff) => {
                    self.high = Some(unit);
                    continue;
                }
                (Some(high), 0xdc00..=0xdfff) => {
                    let code =
                        0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(unit) - 0xdc00);
                    char::from_u32(code).ok_or_else(Self::invalid)?
                }
                (None, unit) => char::from_u32(u32::from(unit)).ok_or_else(Self::invalid)?,
                (Some(_), _) => return Err(Self::invalid()),
            };
            let mut encoded = [0; 4];
            self.out
                .extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
        }
        Ok(true)
    }
}

impl<R: Read> Read for Utf16Text<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() {
            if !self.fill()? {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.out.len() - self.at);
        buf[..n].copy_from_slice(&self.out[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The dash operand: standard input where a screen is read, standard
/// output where one is written (`render --out -`, #469). One constant,
/// because it is one convention — a reader who meets `-` in either
/// position should not have to ask which stream is meant.
const STDIN: &str = "-";
/// What a diagnostic calls it, since `-: ...` reads as a stray flag.
const STDIN_NAME: &str = "<stdin>";

/// The most `diff` and `render` read of an input in the text format, in
/// bytes (#653). Without a bound, `render --text /dev/zero` or `yes |
/// render --text -` grew until the allocator or the OOM killer stopped it.
///
/// The text format holds a grid and nothing else, at most 1000x1000 cells
/// since #583, so the bound can sit above the largest such file termlens
/// writes and refuse nothing a release wrote: 1000x1000 cells, each as full
/// as vt100 fills one (21 bytes) and styled unlike its neighbours with every
/// token a `styles:` span carries, come to about 110 MB.
///
/// JSON has no such ceiling and is not held to this (#777). Its history
/// grows with `scrollback(n)` and its images with `capture_graphics(n)`,
/// neither bounded: 50,000 rows of styled history on 120x40 are 1.25 GiB of
/// the compact JSON `TERMLENS_ARTIFACT_DIR` writes, which the 1 GiB bound
/// once held to both formats refused. JSON is parsed as it is read instead
/// ([`read_json`]), holding what the file declares (#713, #778) rather than
/// the file.
const MAX_INPUT: usize = 1 << 30;

/// Read all of `reader`, or `None` once it holds more than `limit` bytes
/// ([`MAX_INPUT`] outside the tests). `hint` is the expected length (a
/// regular file's size, else 0).
///
/// The buffer never grows past `limit + 1` bytes: each round reads at
/// most what the buffer already has room for, and the room is doubled up to
/// that cap, so the refusal costs the bound and not the next power of two a
/// plain `read_to_end` would have reserved for the extra byte. A reservation
/// the allocator refuses is an error to report, not an abort.
fn read_bounded(mut reader: impl Read, hint: usize, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let cap = limit + 1;
    let mut buf: Vec<u8> = Vec::new();
    // One more than the hint, so a file read in full is seen to end
    // without growing the buffer for the probe.
    buf.try_reserve_exact(hint.saturating_add(1).max(8 * 1024).min(cap))?;
    loop {
        let room = buf.capacity() - buf.len();
        let read = (&mut reader).take(room as u64).read_to_end(&mut buf)?;
        if buf.len() > limit {
            return Ok(None);
        }
        if read < room {
            return Ok(Some(buf));
        }
        let grown = buf.capacity().saturating_mul(2).min(cap);
        buf.try_reserve_exact(grown - buf.len())?;
    }
}

/// How long `inspect` gives the reap to land after the wait ends, so the
/// trailer says exited when the program did exit. Only ever paid in full by
/// a child that is genuinely still running, and only after the wait itself
/// has ended.
///
/// On Unix the exit closes the terminal, the EOF ends the wait, and the
/// kernel can report that close a scheduling hair before the child's status
/// is collectable — the stress run caught the gap (#374, iteration 3 of 25
/// on a loaded 16-thread runner). 500 ms, the width the library gives its
/// own post-reap drain, covers it.
///
/// Windows needs longer (#501). ConPTY never reports the terminal closing,
/// so a program that has just exited ends the wait by the silence window,
/// not an EOF, and the reap then has to cover everything between the
/// program's last byte and its exit status: an MSYS `sh` under load took
/// more than the 300 + 500 ms that left it, and was reported still running.
const REAP_GRACE: Duration = if cfg!(windows) {
    Duration::from_secs(2)
} else {
    Duration::from_millis(500)
};

/// insta writes `---\n<metadata>\n---\n` above the content; the content is
/// what was snapshotted.
fn strip_insta_header(text: &str) -> &str {
    text.strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n").map(|end| &rest[end + 5..]))
        .unwrap_or(text)
}

/// `inspect` before 0.11 wrote its `--- exited: … ---` trailer to stdout,
/// so a screen saved with `> file` then carried it (#340). The trailer now
/// goes to stderr, and a file saved that way still reads: the last
/// non-blank line is dropped when it is one of the trailers `inspect`
/// writes — exactly those, so a grid row that happens to start with `---`
/// is left alone — and lies past the rows the header declares. `Display`
/// writes every row, so the trailer always followed them; a line among
/// them is a row of the grid, whatever it reads. A screen saved without
/// its `styles:` block (`assert_snapshot!(t.screen())`) ends on its last
/// row, and a program that runs `inspect` in its own terminal shows the
/// trailer there: dropping that row made `diff` call two different
/// screens the same. `--- still running` is matched as a prefix so that
/// both of the two still-running trailers (#374) and the single one every
/// release up to 0.11.2 wrote are all stripped from a saved screen.
fn strip_inspect_trailer(text: &str) -> &str {
    let trimmed = text.trim_end_matches('\n');
    let start = trimmed.rfind('\n').map_or(0, |at| at + 1);
    let last = &trimmed[start..];
    let is_trailer = last.ends_with(" ---")
        && [
            "--- exited: ",
            "--- still running",
            "--- waiting for the program failed: ",
        ]
        .iter()
        .any(|prefix| last.starts_with(prefix));
    // The newline that ends the grid's last row: the header is line 0 and
    // the rows follow it. Without one the text holds no line past them.
    let past_grid = declared_rows(text)
        .and_then(|rows| trimmed.match_indices('\n').nth(usize::from(rows)))
        .is_some_and(|(grid_end, _)| start > grid_end);
    if is_trailer && past_grid {
        &trimmed[..start]
    } else {
        text
    }
}

/// The rows the text format's header on the first line of `text` declares,
/// read as `Screen::parse` reads them, or `None` when it is no header, for
/// `Screen::parse` to refuse.
fn declared_rows(text: &str) -> Option<u16> {
    let header = text.lines().next()?;
    let (size, _) = header.strip_prefix("size: ")?.split_once("cursor:")?;
    let (_, rows) = size.trim().split_once('x')?;
    rows.parse().ok()
}

// ------------------------------------------------------------------------ diff

/// When `diff` colours its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorWhen {
    Auto,
    Always,
    Never,
}

impl ColorWhen {
    fn enabled(self) -> bool {
        match self {
            ColorWhen::Always => true,
            ColorWhen::Never => false,
            ColorWhen::Auto => {
                io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            }
        }
    }
}

/// The WHEN word `--color` takes, in either spelling of the flag, or the
/// diagnostic naming anything else — one list of three words, so the two
/// spellings cannot drift apart (#452).
fn color_when(word: &str) -> Result<ColorWhen, String> {
    match word {
        "auto" => Ok(ColorWhen::Auto),
        "always" => Ok(ColorWhen::Always),
        "never" => Ok(ColorWhen::Never),
        other => Err(format!(
            "--color takes auto, always or never, got {other:?}"
        )),
    }
}

fn diff(args: &[String]) -> ExitCode {
    let mut color = ColorWhen::Auto;
    let mut files = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return print(&format!("{DIFF_USAGE}\n")),
            "--version" => return print(&version()),
            "--color" => {
                // A WHEN that is not there is its own diagnostic, in the
                // shape every other flag's missing value takes — not the
                // `Some("before.snap")`/`None` the raw Option printed while
                // quietly eating the operand (#452).
                let Some(word) = args.next() else {
                    return fail("--color needs a WHEN argument");
                };
                match color_when(word) {
                    Ok(when) => color = when,
                    Err(e) => return fail(&e),
                }
            }
            other if other.starts_with("--color=") => {
                match color_when(&other["--color=".len()..]) {
                    Ok(when) => color = when,
                    Err(e) => return fail(&e),
                }
            }
            // The end of the options (#650), as for `inspect`: everything
            // after it is an operand, so a file whose name begins with `-`
            // can be named. A `-` after it is still standard input.
            "--" => {
                files.extend(args.by_ref());
                break;
            }
            other if other.starts_with('-') && other != STDIN => {
                return fail(&format!(
                    "unknown option {other:?} (try `termlens diff --help`)"
                ));
            }
            _ => files.push(arg),
        }
    }
    let [a, b] = files.as_slice() else {
        return usage_error(DIFF_USAGE);
    };
    // Standard input can be consumed once, so it can be one operand and not
    // both — said plainly here rather than left to look like an empty second
    // screen further down (#317).
    if a.as_str() == STDIN && b.as_str() == STDIN {
        return fail("only one of the two screens can be `-`: stdin is read once");
    }
    // Left first, so `diff a.snap -` and `diff - b.snap` both read the pipe
    // at the point the argument order says they do — and a left operand
    // that cannot be read is reported before the right one is touched, so
    // `diff missing.snap -` does not sit waiting for a stdin it will never
    // use (#651).
    //
    // The mirror takes one step out of that order (#715). With `-` on the
    // left, the right operand is opened and measured before standard input
    // is read, so `diff - missing.snap` does not wait either; the two are
    // then read in argument order all the same.
    let right = if a.as_str() == STDIN {
        match open(b, MAX_INPUT) {
            Ok(source) => Some(source),
            Err(e) => return fail(&e),
        }
    } else {
        None
    };
    let before = match load(a) {
        Ok(screen) => screen,
        Err(e) => return fail(&e),
    };
    let after = match right.map_or_else(|| load(b), |source| read(source, MAX_INPUT)) {
        Ok(screen) => screen,
        Err(e) => return fail(&e),
    };
    let diff = before.diff(&after);
    let rendered = if color.enabled() {
        colored(&before, &after, &diff)
    } else {
        diff.to_string()
    };
    // Exactly one newline at the end, whichever rendering this is: the
    // plain one already ends its last line, "no difference" and the
    // coloured one do not. Adding one regardless left a blank line after
    // every plain diff, in a pipe and in the report action's summary (#652).
    let code = emit(|out| {
        out.write_all(rendered.as_bytes())?;
        if rendered.ends_with('\n') {
            Ok(())
        } else {
            out.write_all(b"\n")
        }
    });
    if code != ExitCode::SUCCESS {
        return code;
    }
    if diff.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Whether `line` is one of the plain rendering's changed-row lines, the
/// `{row:>3} │…│…` shape `ScreenDiff`'s `Display` writes
/// (`crates/termlens/src/screen/diff.rs`). The row number is right-aligned,
/// so before the first frame there are only digits and spaces and at least
/// one digit — which no header or trailer line is, so the shape is where
/// the colour rendering's body begins.
fn is_row_line(line: &str) -> bool {
    let Some((number, _)) = line.split_once('│') else {
        return false;
    };
    let Some(number) = number.strip_suffix(' ') else {
        return false;
    };
    number.chars().any(|c| c.is_ascii_digit())
        && number.chars().all(|c| c.is_ascii_digit() || c == ' ')
}

/// The diff for a terminal: the plain rendering's header and trailer, and
/// each changed row side by side with its changed cells painted — red for
/// what `before` showed, green for what `after` shows — in place of the
/// `^` marker line, which colour makes redundant.
///
/// This owns the body — rows are rebuilt from the screens, painted cell by
/// cell, and the marker lines dropped with them — and passes everything
/// else through as printed: the header (every line before the first row,
/// so the overlap note of a differently sized comparison is carried too,
/// #365) and the trailer (the unchanged-row count and the style runs).
fn colored(before: &Screen, after: &Screen, diff: &ScreenDiff) -> String {
    let plain = diff.to_string();
    if diff.is_empty() {
        return plain;
    }
    let mut lines = plain.lines();
    let mut out = String::new();
    // The header is every line before the first row: one today, two when
    // the sizes differ and the second says what was clipped. Found by the
    // row's shape rather than a line count, so a header line added later
    // is passed through without touching this. The row line itself is
    // consumed here and rebuilt below.
    for line in lines.by_ref() {
        if is_row_line(line) {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    let mut changed_rows: Vec<u16> = diff.cells().map(|(row, _, _, _)| row).collect();
    changed_rows.dedup();
    // Collected once: asking the diff about every painted cell made a
    // full-screen change quadratic (#595).
    let changed: HashSet<(u16, u16)> = diff.cells().map(|(row, col, _, _)| (row, col)).collect();
    // The overlap's columns, as the plain rendering clips its rows to them
    // (#649): painting each screen across its own width printed the wider
    // side whole, past the note saying the rest is clipped.
    let cols = before.cols().min(after.cols());
    for row in changed_rows {
        // The row's cells in the overlap, each as `(text, changed)`. A wide
        // character whose second column falls past the overlap does not fit
        // in it and is one blank, as in the plain rendering — and so is one
        // with no second column at all, stranded by a resize in a file
        // 0.11.6 or earlier wrote (#781).
        let cells = |screen: &Screen| -> Vec<(String, bool)> {
            let mut cells = Vec::new();
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let stranded = cell.is_wide()
                    && (col + 1 >= cols
                        || !screen
                            .cell(row, col + 1)
                            .is_some_and(termlens::Cell::is_wide_continuation));
                let text = if cell.contents().is_empty() || stranded {
                    " "
                } else {
                    cell.contents()
                };
                cells.push((text.to_owned(), changed.contains(&(row, col))));
            }
            cells
        };
        let paint = |cells: &[(String, bool)], sgr: &str| -> String {
            cells
                .iter()
                .map(|(text, changed)| {
                    if *changed {
                        format!("\x1b[{sgr}m{text}\x1b[0m")
                    } else {
                        text.clone()
                    }
                })
                .collect()
        };
        // The before side keeps the overlap's full width so the separator
        // stays in one column down the listing. The after side is trimmed
        // like a row, by cell: a trailing blank is trimmed painted or not,
        // since a coloured blank shows nothing, and trimming the painted
        // string instead left its `\x1b[32m \x1b[0m` runs behind.
        let mut after_cells = cells(after);
        while after_cells.last().is_some_and(|(text, _)| text == " ") {
            after_cells.pop();
        }
        out.push_str(&format!(
            "\n{row:>3} │{}│{}",
            paint(&cells(before), "31"),
            paint(&after_cells, "32")
        ));
    }
    // The trailer: the unchanged-row count and the style runs, as printed.
    for line in lines.filter(|l| l.starts_with('…') || l.starts_with("styles:")) {
        out.push('\n');
        out.push_str(line);
    }
    out
}

// ---------------------------------------------------------------------- render

/// A contradictory `render` request: the reason on one line, then the usage,
/// and exit 2 — what a second operand already gets, with the conflict named
/// so the reader does not have to find it in their own command line.
/// Returned before anything is opened, so `--out` creates no file.
fn render_usage_error(reason: &str) -> ExitCode {
    let _ = report(&format!("termlens: {reason}\n\n{RENDER_USAGE}"));
    ExitCode::from(2)
}

fn render(args: &[String]) -> ExitCode {
    let mut format: Option<&str> = None;
    let mut files = Vec::new();
    let mut out_path: Option<&str> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return print(&format!("{RENDER_USAGE}\n")),
            "--version" => return print(&version()),
            // One format and one `--out`, for the reason a second operand is
            // refused below (#364): the last one winning is silent, and in a
            // script the two usually come from two variables, so the loser
            // is the one somebody meant (#450). A repeat of the *same* flag
            // is refused too — it is harmless on its own, but it is the same
            // shape as the mistake, and one rule is easier to state.
            "--svg" | "--html" | "--ansi" | "--text" | "--json" => {
                if let Some(first) = format {
                    return render_usage_error(&if first == arg {
                        format!("{arg} is given twice; render writes one format")
                    } else {
                        format!("{first} and {arg} are two formats; render writes one")
                    });
                }
                format = Some(arg.as_str());
            }
            "--out" => match args.next() {
                // The same refusal as the `--out=` spelling below (#451):
                // an empty PATH is a missing one, not a file named "" (#594).
                Some(path) if path.is_empty() => return fail("--out needs a PATH argument"),
                Some(path) => {
                    if out_path.is_some() {
                        return render_usage_error("--out is given twice; render writes one file");
                    }
                    out_path = Some(path.as_str());
                }
                None => return fail("--out needs a PATH argument"),
            },
            other if other.starts_with("--out=") => {
                let path = &other["--out=".len()..];
                if path.is_empty() {
                    return fail("--out needs a PATH argument");
                }
                if out_path.is_some() {
                    return render_usage_error("--out is given twice; render writes one file");
                }
                out_path = Some(path);
            }
            // The end of the options (#650); see `diff`.
            "--" => {
                files.extend(args.by_ref());
                break;
            }
            other if other.starts_with('-') && other != STDIN => {
                return fail(&format!(
                    "unknown option {other:?} (try `termlens render --help`)"
                ));
            }
            _ => files.push(arg),
        }
    }
    // The operand is the whole input: two of them are ambiguous, and letting
    // the last win is how a stale path renders a screen nobody named (#364).
    let (Some(format), [file]) = (format, files.as_slice()) else {
        return usage_error(RENDER_USAGE);
    };
    let screen = match load(file) {
        Ok(screen) => screen,
        Err(e) => return fail(&e),
    };
    // The SVG, the HTML and the ANSI are one string each, made here, before
    // the output is opened: a file is then open for the write alone (#927).
    let whole = match format {
        "--svg" => Some(screen.to_svg()),
        "--html" => Some(screen.to_html()),
        "--ansi" => Some(screen.to_ansi()),
        _ => None,
    };
    // The text and the JSON are written as they are made (#777), through a
    // buffer.
    let write = |out: &mut dyn Write| -> io::Result<()> {
        if let Some(whole) = &whole {
            out.write_all(whole.as_bytes())
        } else if format == "--json" {
            // Pretty-printed and newline-terminated, the shape the corpus
            // commits: a saved screen a human diffs, and one `load` reads
            // back.
            serde_json::to_writer_pretty(&mut *out, &screen)?;
            out.write_all(b"\n")
        } else {
            writeln!(out, "{}", screen.with_styles())
        }
    };
    // The file is written here, after the screen parsed, and not before
    // (#313): `termlens render … > out.svg` truncates out.svg in the shell
    // before the process runs, so a failing render leaves an empty file
    // behind. --out cannot, because nothing is opened until the screen is
    // read, and a write that fails leaves the file as it was. `--out -` is
    // stdout, the same stream every other `-` operand already is (#469).
    // Treating it as a filename wrote `./-` and printed nothing.
    match out_path {
        Some(STDIN) | None => emit(write),
        Some(path) => match write_out(Path::new(path), &write) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&format!("{}: {e}", shown(path))),
        },
    }
}

/// Writes a rendering, the same bytes on every call: [`rewrite`] calls it
/// twice rather than hold a screen's JSON, which has no bound (#777).
type Rendering<'a> = &'a dyn Fn(&mut dyn Write) -> io::Result<()>;

/// `write`'s rendering into `out`, through a buffer.
fn render_to(out: impl Write, write: Rendering<'_>) -> io::Result<()> {
    let mut out = io::BufWriter::with_capacity(HEAD, out);
    write(&mut out)?;
    out.flush()
}

/// Write a rendering to `path` so that a write that fails, for a full disk
/// or a file size limit, leaves a file already there as it was, and leaves
/// none where there was none.
///
/// A file already at `path` is written into ([`rewrite`]), not replaced. A
/// new file renamed over it once whole is the usual way to make that
/// promise, but it is another file: it has links, an owner, a group and an
/// ACL of its own (#912), it holds a private file's rendering where others
/// may read it (#913), a run that is killed leaves it behind (#927), and
/// there is no room for its name beside a long one (#928).
///
/// A device or a pipe (`/dev/stdout`, a process substitution) holds nothing
/// a failed write could spoil, and is written as the rendering comes.
fn write_out(path: &Path, write: Rendering<'_>) -> io::Result<()> {
    // From before a new file is there: no run that is ended leaves an empty
    // one behind. Making it waits for nobody.
    let held = HeldSignals::hold();
    let Some((file, made)) = make(path)? else {
        // Opening what is there can wait, for a pipe's reader.
        drop(held);
        // `create` although it is there, as the shell's `>` does: Linux then
        // refuses another user's file in a directory such as `/tmp`.
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        // Windows has no metadata for a device such as `NUL`.
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return render_to(file, write);
        }
        let _held = HeldSignals::hold();
        return rewrite(&file, write);
    };
    // `NUL` again, should Windows take it for a new file.
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return render_to(file, write);
    }
    let written = rewrite(&file, write);
    drop(file);
    if written.is_err() {
        // By the name it was made under. Looking `path` up again, through a
        // link that somebody had put there in the meantime, removed the file
        // that link pointed at.
        let _ = std::fs::remove_file(&made);
    }
    written
}

/// A new, empty file at `path` and the name it was made under, or `None`
/// where something is there already. It takes the place of nothing and
/// follows no link but one that leads to nothing: the file such a link
/// names is the one to make, and the link stays.
fn make(path: &Path) -> io::Result<Option<(File, PathBuf)>> {
    let new = |at: PathBuf| {
        let file = OpenOptions::new().write(true).create_new(true).open(&at);
        match file {
            Ok(file) => Ok(Some((file, at))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(e),
        }
    };
    let made = new(path.to_owned())?;
    let nothing = || std::fs::metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    if made.is_none() && nothing() {
        return new(pointed_at(path));
    }
    Ok(made)
}

/// Where the symbolic links at `path` lead, whether anything is there or not.
fn pointed_at(path: &Path) -> PathBuf {
    let mut at = path.to_owned();
    // As many as Linux follows.
    for _ in 0..40 {
        let Ok(to) = std::fs::read_link(&at) else {
            break;
        };
        at = at.parent().unwrap_or(Path::new("")).join(to);
    }
    at
}

/// Make a rendering the whole of `file`, a regular file opened for writing
/// and not truncated, so that a write there is no room for leaves it as it
/// was.
///
/// What falls past the file's end goes first ([`extend`]). It is the part
/// that needs room the file does not have, so a full disk, a quota or a size
/// limit refuses it before a byte the file holds is touched, and cutting it
/// off again puts the file back. The rest then lands on bytes the file has
/// already.
///
/// A file system that puts changed bytes in a new place (btrfs, ZFS) can
/// want room for those too. Nothing can reserve it, so there a full disk
/// can still stop the second part half way, and the error says so.
fn rewrite(mut file: &File, write: Rendering<'_>) -> io::Result<()> {
    let old = file.metadata()?.len();
    let len = extend(file, old, write).inspect_err(|_| {
        let _ = file.set_len(old);
    })?;
    if old == 0 {
        return Ok(());
    }
    file.rewind()
        .and_then(|()| render_to(Part::of(file, 0..old), write))
        .and_then(|()| file.set_len(len))
        .map_err(|e| {
            let spoiled = format!("{e}; the file now holds part of the new rendering");
            io::Error::new(e.kind(), spoiled)
        })
}

/// Write what of a rendering falls past `old`, the length of `file`, as far
/// as the disk, and give the rendering's length.
fn extend(mut file: &File, old: u64, write: Rendering<'_>) -> io::Result<u64> {
    // An empty file is never sought in: not everything that passes for a
    // regular file allows it.
    if old > 0 {
        file.seek(SeekFrom::Start(old))?;
    }
    let mut past = Part::of(file, old..u64::MAX);
    render_to(&mut past, write)?;
    if past.at > old {
        // A full disk can show only when the data reaches it. A file system
        // that has no such call cannot be asked, which is no failed write.
        match file.sync_data() {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) => {}
            synced => synced?,
        }
    } else if past.at > 0 {
        // Nothing falls past the end, but a size limit counts from the
        // start of the file, so it can refuse bytes inside it too. The last
        // one goes first, to be refused before any other is written.
        file.seek(SeekFrom::Start(past.at - 1))?;
        file.write_all(&[past.last])?;
    }
    Ok(past.at)
}

/// The part of a rendering that falls in `kept`, written to `file` from
/// where it stands; the rest is only counted.
struct Part<'a> {
    file: &'a File,
    kept: Range<u64>,
    /// The bytes of the rendering so far, and the last of them.
    at: u64,
    last: u8,
}

impl<'a> Part<'a> {
    fn of(file: &'a File, kept: Range<u64>) -> Self {
        Self {
            file,
            kept,
            at: 0,
            last: 0,
        }
    }
}

impl Write for Part<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // How far into `bytes` an offset of the rendering falls.
        let within = |offset: u64| {
            usize::try_from(offset.saturating_sub(self.at))
                .map_or(bytes.len(), |offset| offset.min(bytes.len()))
        };
        self.file
            .write_all(&bytes[within(self.kept.start)..within(self.kept.end)])?;
        self.at += bytes.len() as u64;
        self.last = *bytes.last().unwrap_or(&self.last);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// While it lives, Ctrl-C, `SIGTERM` and `SIGHUP` wait: a run they ended in
/// the middle of [`rewrite`] would leave neither the old file nor the new
/// one. They end it as soon as the write is over, but for one that whoever
/// started the run had blocked, which stays so.
///
/// `SIGXFSZ`, which ends a program that writes past its file size limit
/// (`ulimit -f`), stays held for good. Held back, it leaves the write to
/// fail, as on a full disk, and the file to be put back (#927).
struct HeldSignals {
    /// The signal mask to go back to.
    #[cfg(unix)]
    before: libc::sigset_t,
}

#[cfg(unix)]
impl HeldSignals {
    fn hold() -> Self {
        Self::mask(None, &[libc::SIGXFSZ]);
        let waiting = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
        Self {
            before: Self::mask(None, &waiting),
        }
    }

    /// Block `signals` and those of `base`, or of the mask as it is, and no
    /// others. Gives the mask that was in force.
    fn mask(base: Option<libc::sigset_t>, signals: &[libc::c_int]) -> libc::sigset_t {
        // SAFETY: `sigset_t` is plain data for which all zeros is a value.
        // The first call, given no set, changes nothing and writes the mask
        // there, before `sigaddset` reads it. The calls borrow the sets for
        // their own length alone. A null pointer for the old mask asks for
        // none.
        #[allow(unsafe_code)]
        unsafe {
            let mut old: libc::sigset_t = std::mem::zeroed();
            libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut old);
            let mut new = base.unwrap_or(old);
            for &signal in signals {
                libc::sigaddset(&mut new, signal);
            }
            libc::pthread_sigmask(libc::SIG_SETMASK, &new, std::ptr::null_mut());
            old
        }
    }
}

impl Drop for HeldSignals {
    fn drop(&mut self) {
        #[cfg(unix)]
        Self::mask(Some(self.before), &[]);
    }
}

#[cfg(not(unix))]
impl HeldSignals {
    fn hold() -> Self {
        Self {}
    }
}

// --------------------------------------------------------------------- inspect

/// The value after `flag`, or the one-line diagnostic every flag shares.
fn take<T>(
    args: &mut impl Iterator<Item = OsString>,
    flag: &str,
    kind: &str,
    example: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    let Some(raw) = args.next() else {
        return Err(format!("{flag} needs a {kind} argument"));
    };
    let raw = utf8(raw)?;
    parse(&raw).ok_or_else(|| format!("bad {flag} {raw:?}, expected e.g. {example}"))
}

/// The `--timeout` a deadline can be built from. `Instant + Duration`
/// panics on overflow, so a value the clock cannot add — `u64::MAX` seconds
/// — is refused here, naming the flag, rather than panicking after the
/// program was spawned (#594). The hour of headroom covers the grace
/// periods added on top of it later.
fn timeout_secs(spec: &str) -> Option<Duration> {
    let timeout = Duration::from_secs(spec.parse().ok()?);
    Instant::now().checked_add(timeout.checked_add(Duration::from_secs(3600))?)?;
    Some(timeout)
}

/// Whether an argument is an option: it begins with `-` and is not `-`.
fn is_option(arg: &OsStr) -> bool {
    arg.as_encoded_bytes().starts_with(b"-") && arg != STDIN
}

/// What `inspect` writes to stdout, which is two different jobs.
///
/// A terminal is a person looking: the plain text they already read, or
/// with `--ansi` the header over the screen painted in colour. Anything
/// else — a redirect, a pipe — is a saved screen somebody means to read
/// back, so it gets `with_styles`: the text format *with* its `styles:`
/// block, which is the only one of the two that carries colour.
///
/// That split is what #454 and #478 each asked for from one side.
/// Without the block a redirect lost every style, so `diff` called bold
/// red and bold green the same picture (#454). With `to_ansi` a redirect
/// wrote C0 controls the snapshot format refuses, so `render` and `diff`
/// would not read back what `inspect --ansi > file` had just written
/// (#478). Both are the same mistake — writing the *viewing* rendering
/// to a file — and `is_terminal` is what tells the two jobs apart.
fn inspect_render(screen: &Screen, ansi: bool) -> String {
    if !io::stdout().is_terminal() {
        screen.with_styles().to_string()
    } else if ansi {
        let header = screen.to_string();
        let header = header.lines().next().unwrap_or_default();
        format!("{header}\n{}", screen.to_ansi())
    } else {
        screen.to_string()
    }
}

/// Whether the program has put anything on the grid yet: a visible
/// character, or a cursor that has moved. A blank screen with the cursor at
/// the origin is what a PTY looks like before its program writes a byte —
/// and it is also what a program that clears and homes without painting
/// looks like, which is why that case waits for the exit or the deadline,
/// exactly as every release up to 0.11.2 did.
fn shows_something(screen: &termlens::Screen) -> bool {
    let (row, col, _) = screen.cursor();
    (row, col) != (0, 0) || !screen.text().trim().is_empty()
}

/// Waits until the program has drawn its screen: something is on it, and the
/// output has been quiet for `idle`, or has ended. Both within `timeout`.
fn wait_drawn(t: &mut Terminal, idle: Duration, timeout: Duration) -> termlens::Result<()> {
    let deadline = Instant::now() + timeout;
    t.wait_until_for(shows_something, timeout)?;
    t.wait_idle_for(idle, deadline.saturating_duration_since(Instant::now()))
}

/// Leaves the program `time`, or less if it ends: a wait for nothing.
fn leave(t: &mut Terminal, time: Duration) {
    let _ = t.wait_until_for(|_| false, time);
}

/// What `inspect` does with the program before it prints the screen, in the
/// order in which the options are written (#1034).
enum Step {
    Wait(String),
    /// The key, and how it was written.
    Press(Press, String),
    Type(String),
}

/// A key that `--press` names.
#[derive(Debug, Clone, Copy)]
enum Press {
    Key(Key),
    Chord(Chord),
    /// The one combination that has bytes and neither of the two (#1022).
    AltEnter,
}

/// How long an Esc is left alone. A terminal writes Alt with a key as Esc and
/// the key, so one that follows at once is read as that.
const AFTER_ESC: Duration = Duration::from_millis(50);

/// The key that `spec` names: a character, or a name in capitals or not, with
/// `Ctrl-`, `Alt-` and `Shift-` before it. What a terminal cannot send is
/// refused here, before the program is started.
fn parse_key(spec: &str) -> Result<Press, String> {
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    let mut name = spec;
    while let Some((modifier, rest)) = name.split_once(['-', '+']).filter(|(_, r)| !r.is_empty()) {
        match modifier.to_ascii_lowercase().as_str() {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => break,
        }
        name = rest;
    }
    let mut chars = name.chars();
    let key = match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Key::Char(c),
        _ => key_named(&name.to_ascii_lowercase()).ok_or_else(|| {
            format!(
                "bad --press {spec:?}, expected e.g. j, Enter, Esc, Tab, Space, Backspace, Up, \
                 PageDown, F5, Ctrl-c, Alt-x or Shift-Up"
            )
        })?,
    };
    let moves = !matches!(
        key,
        Key::Char(_) | Key::Enter | Key::Esc | Key::Tab | Key::BackTab | Key::Backspace
    );
    Ok(match (key, ctrl, alt, shift) {
        (key, false, false, false) => Press::Key(key),
        (Key::Char(c), true, false, false)
            if c.is_ascii_alphabetic() || " @[\\]^_?".contains(c) =>
        {
            Press::Key(Key::Ctrl(c))
        }
        (Key::Char(c), false, true, false) => Press::Key(Key::Alt(c)),
        (Key::Tab, false, false, true) => Press::Key(Key::BackTab),
        (Key::Enter, false, true, false) => Press::AltEnter,
        (key, ..) if moves => {
            let mut chord = if ctrl {
                key.ctrl()
            } else if alt {
                key.alt()
            } else {
                key.shift()
            };
            if alt {
                chord = chord.alt();
            }
            if shift {
                chord = chord.shift();
            }
            Press::Chord(chord)
        }
        _ => {
            return Err(format!(
                "bad --press {spec:?}: a terminal has no code for this combination"
            ))
        }
    })
}

/// The key with this name, which is in small letters.
fn key_named(name: &str) -> Option<Key> {
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse().ok()) {
        return (1..=12).contains(&n).then_some(Key::F(n));
    }
    Some(match name {
        "space" => Key::Char(' '),
        "enter" | "return" => Key::Enter,
        "esc" | "escape" => Key::Esc,
        "tab" => Key::Tab,
        "backtab" => Key::BackTab,
        "backspace" => Key::Backspace,
        "insert" | "ins" => Key::Insert,
        "delete" | "del" => Key::Delete,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => return None,
    })
}

/// Does `steps` in their order. The error is the message that says which of
/// them failed, with the screen under it.
fn take_steps(
    t: &mut Terminal,
    steps: &[Step],
    idle: Duration,
    timeout: Duration,
) -> Result<(), String> {
    // A key that comes before the program has set up its terminal is changed
    // or lost, so the first one waits for a drawn screen, as the end does.
    // What a `--wait` has found is drawn already.
    if !matches!(steps.first(), None | Some(Step::Wait(_))) {
        let _ = wait_drawn(t, idle, timeout);
    }
    for step in steps {
        let (option, sent) = match step {
            Step::Wait(text) => match t.wait_until(|screen| screen.contains(text)) {
                Ok(_) => continue,
                Err(termlens::Error::Timeout { screen, .. }) => {
                    return Err(format!(
                        "--wait {text:?}: the text did not appear within {timeout:?}\n\
                         --- screen at timeout ---\n{screen}"
                    ))
                }
                Err(termlens::Error::Eof { screen, .. }) => {
                    return Err(format!(
                        "--wait {text:?}: the program closed the terminal before the text \
                         appeared\n--- final screen ---\n{screen}"
                    ))
                }
                Err(e) => return Err(format!("--wait {text:?}: {e}")),
            },
            Step::Press(press, spec) => {
                let sent = match *press {
                    Press::Key(key) => t.send(key),
                    Press::Chord(chord) => t.send(chord),
                    Press::AltEnter => t.send_str("\x1b\r"),
                };
                if sent.is_ok() && matches!(press, Press::Key(Key::Esc)) {
                    leave(t, AFTER_ESC);
                }
                (format!("--press {spec}"), sent)
            }
            Step::Type(text) => (format!("--type {text:?}"), t.send_str(text)),
        };
        sent.map_err(|e| format!("{option}: {e}"))?;
    }
    // Silence counts from the last output, and after a key that can be long
    // ago: without this, the screen from before the key would count as drawn.
    if !matches!(steps.last(), None | Some(Step::Wait(_))) {
        leave(t, idle);
    }
    Ok(())
}

fn inspect(args: Vec<OsString>) -> ExitCode {
    // The library writes every screen-carrying error to
    // `TERMLENS_ARTIFACT_DIR`, which is right for a failing test. Here a
    // program that exits (`Eof`) or is still running at the deadline
    // (`Timeout`) is a run that ended normally, so the variable is taken
    // out of this process's environment before anything reads it — no
    // thread exists yet — and handed to the program itself when it
    // inherits the environment (#596).
    let artifact_dir = std::env::var_os("TERMLENS_ARTIFACT_DIR");
    std::env::remove_var("TERMLENS_ARTIFACT_DIR");
    let mut args = args.into_iter().peekable();
    let mut size = (80u16, 24u16);
    let mut timeout = Duration::from_secs(5);
    let mut idle = Duration::from_millis(300);
    let mut inherit_env = false;
    let mut ansi = false;
    let mut env = Vec::new();
    let mut cwd: Option<String> = None;
    let mut steps = Vec::new();

    // Options come before the program; everything after it is the
    // program's own, however flag-like it looks.
    while args.peek().is_some_and(|a| is_option(a)) {
        let flag = match utf8(args.next().unwrap_or_default()) {
            Ok(flag) => flag,
            Err(e) => return fail(&e),
        };
        // `--flag=value` is split only for the flags that take a value, so
        // each keeps its own diagnostic for the spelling and the whole token
        // stays in `flag` for the unknown-option message. A value attached
        // to a flag that takes none (`--inherit-env=nonsense`) falls through
        // to the catch-all and is refused there, as `render` refuses
        // `--svg=1`; splitting it would apply the flag and drop the value.
        let (name, inline) = match flag.split_once('=') {
            Some((name, value))
                if matches!(
                    name,
                    "--size"
                        | "--timeout"
                        | "--idle"
                        | "--cwd"
                        | "--env"
                        | "--wait"
                        | "--press"
                        | "--type"
                ) =>
            {
                (name, Some(value))
            }
            _ => (flag.as_str(), None),
        };
        // The inline value first, then the next argument: `take` reads one
        // stream, so both spellings parse and diagnose identically.
        let mut args = inline.map(OsString::from).into_iter().chain(args.by_ref());
        let parsed = match name {
            "-h" | "--help" => return print(&format!("{INSPECT_USAGE}\n")),
            "--version" => return print(&version()),
            "--" => break,
            "--size" => take(&mut args, "--size", "COLSxROWS", "120x40", |spec| {
                let (c, r) = spec.split_once('x')?;
                Some((c.parse().ok()?, r.parse().ok()?))
            })
            .map(|s| size = s),
            "--timeout" => {
                take(&mut args, "--timeout", "SECONDS", "30", timeout_secs).map(|t| timeout = t)
            }
            "--idle" => take(&mut args, "--idle", "MILLIS", "1000", |s| s.parse().ok())
                .map(|millis| idle = Duration::from_millis(millis)),
            "--inherit-env" => {
                inherit_env = true;
                Ok(())
            }
            "--ansi" => {
                ansi = true;
                Ok(())
            }
            // Checked here rather than left to the builder so the diagnostic
            // names the flag the user typed; the builder refuses it too, with
            // a message about `current_dir` the caller never wrote (#312).
            "--cwd" => {
                take(&mut args, "--cwd", "DIR", "/tmp", |s| Some(s.to_owned())).and_then(|dir| {
                    if Path::new(&dir).is_dir() {
                        cwd = Some(dir);
                        Ok(())
                    } else {
                        Err(format!("bad --cwd {dir:?}, not an existing directory"))
                    }
                })
            }
            "--env" => take(&mut args, "--env", "KEY=VALUE", "NO_COLOR=1", |s| {
                let (key, value) = s.split_once('=')?;
                (!key.is_empty()).then(|| (key.to_owned(), value.to_owned()))
            })
            .map(|pair| env.push(pair)),
            // An empty text is on every screen, so waiting for one waits for
            // nothing: most likely a variable that is not set.
            "--wait" => take(&mut args, "--wait", "TEXT", "Ready", |s| {
                (!s.is_empty()).then(|| s.to_owned())
            })
            .map(|text| steps.push(Step::Wait(text))),
            "--press" => take(&mut args, "--press", "KEY", "Enter", |s| Some(s.to_owned()))
                .and_then(|spec| Ok((parse_key(&spec)?, spec)))
                .map(|(press, spec)| steps.push(Step::Press(press, spec))),
            "--type" => take(&mut args, "--type", "TEXT", "hello", |s| Some(s.to_owned()))
                .map(|text| steps.push(Step::Type(text))),
            _ => Err(format!(
                "unknown option {flag:?} (try `termlens inspect --help`)"
            )),
        };
        if let Err(message) = parsed {
            return fail(&message);
        }
    }

    let Some(program) = args.next() else {
        return usage_error(INSPECT_USAGE);
    };

    // A bare name is looked up on PATH, and the child has one only if this
    // process does or `--env` gives one: PATH is passed through when the
    // environment is cleared, and inherited with it under `--inherit-env`.
    // Without one the builder refuses the name with advice for code that
    // called `env_clear()` and `.env(…)`, which a user of the CLI never
    // wrote, so the refusal is made here, naming what that user can do
    // (#785) — as `--cwd` is checked above, for the same reason (#312).
    // "Bare" is the builder's own test: no directory part.
    let bare = Path::new(&program)
        .parent()
        .is_none_or(|dir| dir.as_os_str().is_empty());
    if bare && std::env::var_os("PATH").is_none() && !env.iter().any(|(key, _)| key == "PATH") {
        return fail(&format!(
            "`{}` is a bare program name and there is no PATH to find it in, \
             since termlens has none to pass on, with --inherit-env or without; \
             give the program's absolute path, or a PATH with --env PATH=DIR",
            program.to_string_lossy()
        ));
    }

    let mut builder = Terminal::builder()
        .size(size.0, size.1)
        .timeout(timeout)
        .args(args);
    if !inherit_env {
        builder = builder.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            builder = builder.env("PATH", path);
        }
    } else if let Some(dir) = artifact_dir {
        builder = builder.env("TERMLENS_ARTIFACT_DIR", dir);
    }
    for (key, value) in env {
        builder = builder.env(key, value);
    }
    if let Some(dir) = cwd {
        builder = builder.current_dir(dir);
    }

    let mut t = match builder.spawn(&program) {
        Ok(t) => t,
        Err(e) => {
            let mut message = e.to_string();
            if let Some(words) = program.to_str().and_then(quoted_command) {
                message.push_str(&format!(
                    "\ndid you mean `termlens inspect {words}`, without the quotes?"
                ));
            }
            return fail(&message);
        }
    };

    // The screen to stdout, the trailer to stderr (#340): `inspect … > file`
    // then saves exactly a screen, which `diff` and `render` read back,
    // while a human at a terminal still sees both. Before 0.11 the trailer
    // followed the screen on stdout and no CLI route produced a file the
    // CLI would accept.
    //
    // Resolve on whichever comes first — the program exits, or its output
    // has been silent for `idle` — under the one deadline (#374). Waiting
    // for the exit first charged the full `--timeout` to every TUI that
    // never exits, however complete the screen already was. `wait_idle_for`
    // is that race, not half of it: it also resolves on the EOF that says
    // the child is gone, and its deadline is applied once. The reaping
    // probe then says which arm fired; it only reaps (and drains the final
    // bytes) when the child is already gone, so an exit lands on its own
    // trailer with the finished screen.
    // Two trailers for a child that outlived the wait, because the wait can
    // now end two ways and "at the deadline" is only true of one of them.
    // `wait_idle_for` returning `Ok` means the output went quiet *or* the
    // terminal reached EOF; neither is the deadline, and a TUI snapshotted
    // 200ms into a 30s budget must not claim otherwise.
    let still_running = "--- still running (killed on exit) ---";
    let at_the_deadline = "--- still running at the deadline (killed on exit) ---";
    let reap = |t: &mut termlens::Terminal| match t.wait_exit_for(REAP_GRACE) {
        Ok(status) => format!("--- exited: {status} ---"),
        Err(termlens::Error::Timeout { .. }) => still_running.to_owned(),
        Err(e) => format!("--- waiting for the program failed: {e} ---"),
    };
    // Nothing goes to stdout when a step fails: a screen other than the one
    // that was asked for would be saved as if it were that one (#1034).
    if let Err(message) = take_steps(&mut t, &steps, idle, timeout) {
        let _ = fail(&message);
        let _ = report(&reap(&mut t));
        return ExitCode::from(1);
    }
    // The silence window starts at the program's first output, not at its
    // spawn. `wait_idle_for` measures silence from the last byte, and before
    // the first byte that is the spawn — so a program slower than `idle` to
    // print anything (a cold `sh` under ConPTY, a JVM, anything that works
    // before it paints) came back as a blank screen at exit 0, killed. That
    // is the one outcome that reads as "this program shows nothing", and
    // 0.11.2, which waited for the exit, never produced it. So wait first
    // for something to be silent *after* — or for the program to go, which
    // is `Eof` and keeps `inspect true` instant — and only then race the
    // exit against the silence, in whatever is left of the one deadline.
    let trailer = match wait_drawn(&mut t, idle, timeout) {
        Ok(()) => reap(&mut t),
        // The program went without painting anything, as `true` does.
        Err(termlens::Error::Eof { .. }) => reap(&mut t),
        // Nothing appeared before the deadline, or the output never went
        // silent for `idle`.
        Err(termlens::Error::Timeout { .. }) => at_the_deadline.to_owned(),
        Err(e) => format!("--- waiting for the program failed: {e} ---"),
    };
    let code = emit(|out| writeln!(out, "{}", inspect_render(&t.screen(), ansi)));
    // The trailer is what inspect reports about the program; if stderr
    // cannot take it, say so with the exit code rather than a panic (#594).
    if report(&trailer).is_err() {
        return ExitCode::from(2);
    }
    code
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::{
        decode, json_body, open, parse_key, read, read_bounded, rewrite, strip_inspect_trailer,
        Encoding, Head, JsonText, NotText, Press, Source, Utf16Text, Utf8Text, MAX_DEPTH,
        MAX_STRING,
    };
    use termlens::Screen;

    /// What `--press` sends for `spec`, or why it refuses it.
    fn pressed(spec: &str) -> Result<Vec<u8>, String> {
        parse_key(spec).map(|press| match press {
            Press::Key(key) => key.encode(),
            Press::Chord(chord) => chord.encode(),
            Press::AltEnter => b"\x1b\r".to_vec(),
        })
    }

    /// Every key of `docs/CHEATSHEET.md` has a name here, and its small and
    /// capital letters are the same but for the key that is a letter (#1034).
    #[test]
    fn every_key_of_the_cheat_sheet_has_a_name() {
        let named: [(&str, &[u8]); 41] = [
            ("j", b"j"),
            ("J", b"J"),
            ("-", b"-"),
            ("+", b"+"),
            ("\u{e9}", "\u{e9}".as_bytes()),
            ("Space", b" "),
            ("Enter", b"\r"),
            ("Return", b"\r"),
            ("Esc", b"\x1b"),
            ("Escape", b"\x1b"),
            ("Tab", b"\t"),
            ("Shift-Tab", b"\x1b[Z"),
            ("BackTab", b"\x1b[Z"),
            ("Backspace", b"\x7f"),
            ("Delete", b"\x1b[3~"),
            ("Del", b"\x1b[3~"),
            ("Insert", b"\x1b[2~"),
            ("Ins", b"\x1b[2~"),
            ("Up", b"\x1b[A"),
            ("Down", b"\x1b[B"),
            ("Right", b"\x1b[C"),
            ("Left", b"\x1b[D"),
            ("Home", b"\x1b[H"),
            ("End", b"\x1b[F"),
            ("PageUp", b"\x1b[5~"),
            ("PageDown", b"\x1b[6~"),
            ("F1", b"\x1bOP"),
            ("F5", b"\x1b[15~"),
            ("F12", b"\x1b[24~"),
            ("Ctrl-c", b"\x03"),
            ("Ctrl-Space", b"\0"),
            ("Ctrl-]", b"\x1d"),
            ("Alt-x", b"\x1bx"),
            ("Alt-X", b"\x1bX"),
            ("Alt--", b"\x1b-"),
            ("Alt-Enter", b"\x1b\r"),
            ("Ctrl-Right", b"\x1b[1;5C"),
            ("Shift-Up", b"\x1b[1;2A"),
            ("Alt-PageDown", b"\x1b[6;3~"),
            ("Ctrl-Shift-F5", b"\x1b[15;6~"),
            ("Ctrl-Alt-Shift-Delete", b"\x1b[3;8~"),
        ];
        for (spec, bytes) in named {
            assert_eq!(pressed(spec).as_deref(), Ok(bytes), "{spec}");
            // `Ctrl+c` is the other usual spelling.
            if spec.len() > 2 && !spec.ends_with('-') {
                let plus = spec.replace('-', "+");
                assert_eq!(pressed(&plus).as_deref(), Ok(bytes), "{plus}");
            }
            if !spec.starts_with("Alt-") && spec.chars().count() > 1 {
                for spec in [spec.to_lowercase(), spec.to_uppercase()] {
                    assert_eq!(pressed(&spec).as_deref(), Ok(bytes), "{spec}");
                }
            }
        }
    }

    /// The library panics for a combination that has no bytes, which is right
    /// in a test and was a crash here: `--press Ctrl-1` ended with exit code
    /// 101. Every combination is tried, and each is sent or refused.
    #[test]
    fn a_key_that_a_terminal_cannot_send_is_refused() {
        let names = [
            "Space",
            "Enter",
            "Esc",
            "Tab",
            "BackTab",
            "Backspace",
            "Insert",
            "Delete",
            "Up",
            "Down",
            "Left",
            "Right",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "F1",
            "F12",
            "\u{e9}",
        ];
        let keys = (' '..='~')
            .map(String::from)
            .chain(names.map(str::to_owned));
        for key in keys {
            for before in [
                "",
                "Ctrl-",
                "Alt-",
                "Shift-",
                "Ctrl-Alt-",
                "Ctrl-Shift-",
                "Alt-Shift-",
                "Ctrl-Alt-Shift-",
            ] {
                let spec = format!("{before}{key}");
                match pressed(&spec) {
                    Ok(bytes) => assert!(!bytes.is_empty(), "{spec}"),
                    Err(message) => assert!(
                        message.contains(&format!("{spec:?}: a terminal has no code for")),
                        "{message}"
                    ),
                }
            }
        }
        for spec in [
            "Ctrl-1",
            "Ctrl-Enter",
            "Shift-Enter",
            "Shift-a",
            "Ctrl-Alt-a",
        ] {
            assert!(pressed(spec).is_err(), "{spec}");
        }
        for spec in [
            "", "Foo", "F0", "F13", "F", "Ctrl-", "Ctrl-Foo", "Meta-x", "jj", "--", "\n", "\x1b",
        ] {
            // `F` alone is the letter.
            match pressed(spec) {
                Ok(bytes) => assert_eq!((spec, &*bytes), ("F", &b"F"[..])),
                Err(message) => assert!(
                    message.contains(&format!("bad --press {spec:?}, expected e.g. j, Enter")),
                    "{message}"
                ),
            }
        }
    }

    /// `text` as UTF-16 behind its byte-order mark.
    fn utf16(text: &str, big_endian: bool) -> Vec<u8> {
        std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(|unit| {
                if big_endian {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            })
            .collect()
    }

    /// UTF-16 is read behind its mark in either byte order, surrogate pairs
    /// included, and comes back with the mark for the caller to strip, as
    /// marked UTF-8 does. Without a mark the bytes are UTF-8 or nothing
    /// (#716).
    #[test]
    fn decode_reads_utf8_and_utf16_behind_its_mark() {
        let text = "size: 4x1  cursor: 0,0\n汉字 \u{1f600}";
        assert_eq!(
            decode(text.as_bytes().to_vec(), 1 << 20).as_deref(),
            Ok(text)
        );
        let marked = format!("\u{feff}{text}");
        assert_eq!(
            decode(marked.as_bytes().to_vec(), 1 << 20).as_deref(),
            Ok(marked.as_str())
        );
        for big_endian in [false, true] {
            assert_eq!(
                decode(utf16(text, big_endian), 1 << 20).as_deref(),
                Ok(marked.as_str()),
                "big-endian: {big_endian}"
            );
        }
        // The same units without the mark are not UTF-8, and are not guessed at.
        assert_eq!(
            decode(utf16(text, false)[2..].to_vec(), 1 << 20),
            Err(NotText::Utf8)
        );
        assert_eq!(decode(vec![b'a', 0xff], 1 << 20), Err(NotText::Utf8));
        assert_eq!(decode(Vec::new(), 1 << 20).as_deref(), Ok(""));
        assert_eq!(decode(vec![0xff, 0xfe], 1 << 20).as_deref(), Ok("\u{feff}"));
        // UTF-32's marks, little-endian's beginning with UTF-16LE's, are
        // named and not decoded as something else (#784), from the head
        // that tells JSON apart too.
        for mark in [[0xff, 0xfe, 0, 0], [0, 0, 0xfe, 0xff]] {
            let bytes = [&mark[..], b"s\0\0\0"].concat();
            assert_eq!(super::encoding(&bytes), Encoding::Utf32);
            assert_eq!(decode(bytes.clone(), 1 << 20), Err(NotText::Utf32));
            let head = Head { bytes, ended: true };
            assert_eq!(head.json(), None);
        }
        assert_eq!(
            super::encoding(&[0xff, 0xfe, b's', 0]),
            Encoding::Utf16 { big_endian: false }
        );
    }

    /// Half a code unit, or a surrogate without its other half, is not
    /// UTF-16, and is refused rather than read as U+FFFD (#716).
    #[test]
    fn decode_refuses_broken_utf16() {
        let mut odd = utf16("ok", false);
        odd.push(b'!');
        assert_eq!(decode(odd, 1 << 20), Err(NotText::Utf16));
        for lone in [[0x3d, 0xd8], [0x00, 0xde]] {
            let mut bytes = utf16("ok", false);
            bytes.extend(lone);
            bytes.extend(utf16("ok", false).split_off(2));
            assert_eq!(decode(bytes, 1 << 20), Err(NotText::Utf16), "{lone:02x?}");
        }
    }

    /// The bound is on the text as UTF-8, not only on the bytes read: ten
    /// Han characters are 22 bytes of UTF-16 with the mark and 33 of UTF-8,
    /// so a limit between the two refuses them, and one byte more reads
    /// them (#716).
    #[test]
    fn decode_bounds_utf16_by_its_utf8_length() {
        let bytes = utf16(&"汉".repeat(10), false);
        assert_eq!(bytes.len(), 22);
        assert_eq!(decode(bytes.clone(), 32), Err(NotText::TooLarge));
        let text = decode(bytes, 33).expect("exactly the limit is read");
        assert_eq!(text.len(), 33);
        // The room is what the text measured, not the half again that the
        // bytes could have come to: 18 bytes of ASCII need 11, not 27.
        let ascii = decode(utf16("abcdefgh", false), 1 << 20).expect("ASCII");
        assert!(ascii.capacity() <= 11, "{}", ascii.capacity());
    }

    /// A reader that hands out at most `chunk` bytes per call, so the
    /// bounded read is exercised across many short reads, as a pipe gives.
    struct Trickle<'a> {
        data: &'a [u8],
        chunk: usize,
    }

    impl std::io::Read for Trickle<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = self.data.len().min(self.chunk).min(out.len());
            out[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    /// The bound is inclusive, one byte past it is refused, and the buffer
    /// never reserves more than one byte past it on the way (#653).
    #[test]
    fn read_bounded_takes_the_limit_and_refuses_one_byte_more() {
        let limit = 100_000;
        let data = vec![b'x'; limit + 1];
        for chunk in [1, 7, 4096, limit + 1] {
            for hint in [0, limit, limit + 1, usize::MAX] {
                let whole = read_bounded(
                    Trickle {
                        data: &data[..limit],
                        chunk,
                    },
                    hint,
                    limit,
                )
                .expect("an in-memory read")
                .expect("exactly the limit is read");
                assert_eq!(whole.len(), limit);
                assert!(
                    whole.capacity() <= limit + 1,
                    "{} for {hint}",
                    whole.capacity()
                );
                let over = read_bounded(Trickle { data: &data, chunk }, hint, limit)
                    .expect("an in-memory read");
                assert!(over.is_none(), "{chunk}/{hint}");
            }
        }
        let empty = read_bounded(&b""[..], 0, limit).unwrap().unwrap();
        assert!(empty.is_empty());
        let small = read_bounded(&b"size"[..], 4, limit).unwrap().unwrap();
        assert_eq!(small, b"size");
    }

    /// A saved screen's JSON, pretty as `render --json` writes it.
    fn screen_json() -> String {
        let screen = Screen::parse("size: 6x2  cursor: 1,2\nab 汉\ncd").expect("a screen");
        serde_json::to_string_pretty(&screen).expect("the JSON")
    }

    /// An in-memory operand for [`read`], handed out `chunk` bytes a read.
    fn source(bytes: Vec<u8>, chunk: usize) -> Source<'static> {
        struct Owned {
            data: Vec<u8>,
            at: usize,
            chunk: usize,
        }
        impl std::io::Read for Owned {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                let n = (self.data.len() - self.at).min(self.chunk).min(out.len());
                out[..n].copy_from_slice(&self.data[self.at..self.at + n]);
                self.at += n;
                Ok(n)
            }
        }
        Source {
            name: "t".into(),
            input: Box::new(Owned {
                data: bytes,
                at: 0,
                chunk,
            }),
            len: 0,
            head: None,
        }
    }

    /// JSON is told from the text format by its head, past a byte-order
    /// mark, an insta header (CRLF or not) and the newlines after it, and
    /// is handed to the parser from there: the whitespace left is the
    /// parser's to judge, so a no-break space is passed on and refused
    /// there. A head that ends before the answer is known says nothing,
    /// and is read as the text format is (#777).
    #[test]
    fn json_is_told_from_its_head() {
        assert_eq!(json_body("{\"format\":1}", true), Some(0));
        assert_eq!(json_body("\u{feff}\n\n {}", true), Some(5));
        assert_eq!(json_body(" \t\r\n{}", true), Some(0));
        assert_eq!(json_body("\u{a0}{}", true), Some(0));
        let snap = "---\nsource: tests/a.rs\nexpression: screen\n---\n{}";
        assert_eq!(json_body(snap, true), Some(snap.len() - 2));
        let crlf = "---\r\nsource: a\r\n---x\r\n---\r\n\r\n{}";
        assert_eq!(json_body(crlf, true), Some(crlf.len() - 4));
        assert_eq!(json_body("size: 2x1  cursor: 0,0\n{}", true), None);
        assert_eq!(
            json_body("---\n{}", true),
            None,
            "a header that never closes"
        );
        // Undecided: the head ends inside the header, or in whitespace.
        assert_eq!(json_body("---\nsource: a\n", false), None);
        assert_eq!(json_body("\n\n  ", false), None);
        assert_eq!(json_body("\n\n  {", false), Some(2));

        let head = |bytes: &[u8]| Head {
            bytes: bytes.to_vec(),
            ended: true,
        };
        assert_eq!(head(b"{}").json(), Some((Encoding::Utf8, 0)));
        assert_eq!(head(b"\xef\xbb\xbf{}").json(), Some((Encoding::Utf8, 3)));
        assert_eq!(
            head(&utf16("\n{}", false)).json(),
            Some((Encoding::Utf16 { big_endian: false }, 4))
        );
        assert_eq!(
            head(&utf16("{}", true)).json(),
            Some((Encoding::Utf16 { big_endian: true }, 3))
        );
        assert_eq!(head(b"size: 1x1  cursor: 0,0\nx").json(), None);
        // Bytes that are not UTF-8 before a document: not JSON by its head,
        // and read whole, where the text reading names them.
        assert_eq!(head(b"\xff\n{}").json(), None);
    }

    /// The text format is held to the limit and JSON is not (#777): a
    /// document ten times the limit reads, from a pipe a few bytes at a
    /// time as from a file, and a text-format input one byte past it is
    /// refused. A regular file in the text format is refused by its length
    /// before it is read; a JSON one past the limit is not.
    #[test]
    fn json_is_not_held_to_the_text_limit() {
        let limit = 16 * 1024;
        let json = screen_json();
        assert!(json.len() < limit);
        let padded = format!("{json}{}", " \n".repeat(5 * limit));
        let expected = Screen::parse("size: 6x2  cursor: 1,2\nab 汉\ncd").unwrap();
        for chunk in [1, 7, 4096] {
            let screen = read(source(padded.clone().into_bytes(), chunk), limit)
                .expect("JSON past the limit reads");
            assert_eq!(screen, expected, "chunk {chunk}");
            let marked = [&[0xef, 0xbb, 0xbf][..], padded.as_bytes()].concat();
            assert_eq!(read(source(marked, chunk), limit), Ok(expected.clone()));
            let wide = utf16(&padded, chunk % 2 == 0);
            assert_eq!(read(source(wide, chunk), limit), Ok(expected.clone()));
        }

        let text = format!("size: 6x2  cursor: 1,2\nab 汉\ncd\n{}", "\n".repeat(limit));
        assert_eq!(
            read(source(text.clone().into_bytes(), 7), limit).unwrap_err(),
            "t: larger than 16384 bytes, which no screen in the text format is"
        );
        let fits = &text[..limit];
        assert!(read(source(fits.as_bytes().to_vec(), 7), limit).is_ok());

        let dir = std::env::temp_dir().join(format!("termlens-unit-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big_text, big_json) = (dir.join("big.txt"), dir.join("big.json"));
        std::fs::write(&big_text, &text).unwrap();
        std::fs::write(&big_json, &padded).unwrap();
        let path = big_text.to_str().unwrap();
        let refused = open(path, limit).err().expect("refused by its length");
        assert_eq!(
            refused,
            format!("{path}: larger than 16384 bytes, which no screen in the text format is")
        );
        let source = open(big_json.to_str().unwrap(), limit).expect("JSON opens");
        assert_eq!(read(source, limit), Ok(expected));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run `input` through [`JsonText`] to its end.
    fn pass(input: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        JsonText::new(input).read_to_end(&mut out).map(|_| out)
    }

    /// The parser's buffers are bounded whatever the input's length
    /// (#777): a string is passed to [`MAX_STRING`] bytes and refused a
    /// byte past it, escapes counted and an escaped quote not ending it,
    /// and nesting is passed to [`MAX_DEPTH`] and refused a level past.
    /// Bytes outside strings — whitespace, numbers — are not counted.
    #[test]
    fn json_text_bounds_strings_and_nesting() {
        let string = |len: usize| format!("{{\"title\":\"{}\"}}", "a".repeat(len));
        assert_eq!(
            pass(string(MAX_STRING).as_bytes()).unwrap().len(),
            MAX_STRING + 12
        );
        let err = pass(string(MAX_STRING + 1).as_bytes()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "a string in the JSON runs past 1 MiB, longer than any a saved screen holds"
        );
        let escaped = format!("\"{}\\\"\"", "a".repeat(MAX_STRING - 2));
        assert!(
            pass(escaped.as_bytes()).is_ok(),
            "the escape is two bytes of the string"
        );
        let escaped = format!("\"{}\\\"a\"", "a".repeat(MAX_STRING - 2));
        assert!(
            pass(escaped.as_bytes()).is_err(),
            "and the quote it escapes does not end it"
        );
        let many = "\"aaaa\",".repeat(MAX_STRING);
        assert!(
            pass(format!("[{many}\"\"]").as_bytes()).is_ok(),
            "each string counts alone"
        );
        let outside = format!("[{}0]", " ".repeat(3 * MAX_STRING));
        assert!(pass(outside.as_bytes()).is_ok());

        let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(pass(nested(MAX_DEPTH).as_bytes()).is_ok());
        let err = pass(nested(MAX_DEPTH + 1).as_bytes()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the JSON nests deeper than 128, which no saved screen does"
        );
        assert!(
            pass(format!("\"{}\"", "[".repeat(1000)).as_bytes()).is_ok(),
            "inside a string"
        );

        // Through `read`, a refusal is named as what it is, not as a screen
        // that does not parse; the parser adds where it stopped.
        let long = format!("{{\"title\":\"{}\"}}", "a".repeat(MAX_STRING + 1));
        let err = read(source(long.into_bytes(), 4096), 1 << 30).unwrap_err();
        assert!(
            err.starts_with(
                "t: a string in the JSON runs past 1 MiB, longer than any a saved screen holds"
            ),
            "{err}"
        );
    }

    /// UTF-16 streams as the UTF-8 it reads as, a surrogate pair or a code
    /// unit split across reads included, and half a unit or a lone
    /// surrogate is the error [`decode`] gives it (#716, #777).
    #[test]
    fn utf16_text_streams_as_utf8() {
        let text = "{\"汉字\": \"\u{1f600} ok\"}";
        for big_endian in [false, true] {
            let bytes = utf16(text, big_endian);
            for chunk in [1, 2, 3, 5, 4096] {
                let mut out = Vec::new();
                let mut reader =
                    Utf16Text::new(super::tests::source(bytes.clone(), chunk).input, big_endian);
                reader.read_to_end(&mut out).expect("valid UTF-16");
                assert_eq!(
                    String::from_utf8(out).unwrap(),
                    format!("\u{feff}{text}"),
                    "big-endian {big_endian}, chunk {chunk}"
                );
            }
        }
        let mut odd = utf16("ok", false);
        odd.push(b'!');
        let mut lone = utf16("ok", false);
        lone.extend([0x3d, 0xd8, b'!', 0]);
        let mut unpaired = utf16("ok", false);
        unpaired.extend([0x3d, 0xd8]);
        for bytes in [odd, lone, unpaired] {
            let err = Utf16Text::new(&bytes[..], false)
                .read_to_end(&mut Vec::new())
                .unwrap_err();
            assert_eq!(err.to_string(), "stream did not contain valid UTF-16");
        }
        // A JSON document is refused in the words a text one is.
        let mut json = utf16(&screen_json(), false);
        json.extend([0x3d, 0xd8]);
        assert_eq!(
            read(source(json, 4096), 1 << 30),
            Err("t: stream did not contain valid UTF-16".into())
        );
    }

    /// UTF-8 streams to the parser as it is checked, a character split
    /// across reads carried whole to the next, and bytes that are not
    /// UTF-8 anywhere in the input — inside a string, after the document,
    /// cut off by its end — are the error a text-format input gets, as
    /// they were before JSON streamed (#777): serde_json named one inside a
    /// string "invalid unicode code point" and called the input "not a
    /// termlens Screen", and named one after the document "trailing
    /// characters".
    #[test]
    fn utf8_text_streams_checked() {
        let text = "{\"汉字\": \"\u{1f600} é ok\"}";
        for chunk in [1, 2, 3, 5, 4096] {
            let mut out = Vec::new();
            Utf8Text::new(source(text.as_bytes().to_vec(), chunk).input)
                .read_to_end(&mut out)
                .expect("valid UTF-8");
            assert_eq!(out, text.as_bytes(), "chunk {chunk}");
        }
        let emoji = "\u{1f600}".as_bytes();
        for bytes in [
            // Latin-1's é, a lone continuation byte, an overlong `/`, a
            // surrogate, and an emoji cut off by the end of the input.
            &b"{\"t\": \"caf\xe9\"}"[..],
            &b"{\"t\": \"\x80\"}"[..],
            &b"{\"t\": \"\xc0\xaf\"}"[..],
            &b"{\"t\": \"\xed\xa0\x80\"}"[..],
            &[b"{} ".as_slice(), &emoji[..3]].concat(),
        ] {
            for chunk in [1, 4096] {
                let err = Utf8Text::new(source(bytes.to_vec(), chunk).input)
                    .read_to_end(&mut Vec::new())
                    .unwrap_err();
                assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
                assert_eq!(err.to_string(), "stream did not contain valid UTF-8");
            }
        }
        for tail in [&b"\xe9\n"[..], b""] {
            let json = screen_json().replacen("\"title\": \"\"", "\"title\": \"caf\u{e9}\"", 1);
            let mut bytes = json.into_bytes();
            if tail.is_empty() {
                // The é, recoded as Latin-1, inside the document.
                let at = bytes.windows(2).position(|w| w == b"\xc3\xa9").unwrap();
                bytes.splice(at..at + 2, [0xe9]);
            } else {
                bytes.extend_from_slice(tail);
            }
            assert_eq!(
                read(source(bytes, 4096), 1 << 30),
                Err("t: stream did not contain valid UTF-8".into())
            );
        }
    }

    /// A rendering takes a file over whole, whatever the two lengths and
    /// however it is cut into writes, and one that fails before the file's
    /// own bytes are written over leaves them as they were. A failure after
    /// that says what it left.
    #[test]
    fn a_rewrite_leaves_the_rendering_or_the_file_as_it_was() {
        let path = std::env::temp_dir().join(format!("termlens-rewrite-{}", std::process::id()));
        let refuse = || std::io::Error::other("refused");
        for old in [0, 1, 100, 101, 200_000] {
            let held = vec![b'#'; old];
            for new in [0, 1, 100, 101, 70_001] {
                let rendering: Vec<u8> = (b'a'..=b'z').cycle().take(new).collect();
                for chunk in [7, 100_000] {
                    let calls = std::cell::Cell::new(0);
                    // Refused at the end of the call `failing`.
                    let run = |failing: u32| {
                        std::fs::write(&path, &held).unwrap();
                        calls.set(0);
                        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                        let done = rewrite(&file, &|out| {
                            calls.set(calls.get() + 1);
                            for piece in rendering.chunks(chunk) {
                                out.write_all(piece)?;
                            }
                            (calls.get() != failing).then_some(()).ok_or_else(refuse)
                        });
                        (
                            done.map_err(|e| e.to_string()),
                            std::fs::read(&path).unwrap(),
                        )
                    };
                    let what = format!("{new} bytes over {old}, {chunk} at a time");
                    assert!(run(0) == (Ok(()), rendering.clone()), "{what}");
                    assert!(run(1) == (Err("refused".into()), held.clone()), "{what}");
                    if old > 0 {
                        let spoiled = "refused; the file now holds part of the new rendering";
                        assert_eq!(run(2).0, Err(spoiled.into()), "{what}");
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    /// A trailer is dropped only past the rows the header declares, read
    /// as `Screen::parse` reads the count; a line among them is a row.
    #[test]
    fn only_a_trailer_past_the_declared_rows_is_dropped() {
        let trailer = "--- exited: exit code 0 ---";
        for (text, kept) in [
            // The last of the declared rows.
            (format!("size: 30x1  cursor: 0,0\n{trailer}\n"), None),
            (format!("size: 30x2  cursor: 0,0\nhi\n{trailer}"), None),
            (format!("size: 30x02  cursor: 0,0\nhi\n{trailer}"), None),
            // Past them, after blank rows or a styles block.
            (
                format!("size: 30x1  cursor: 0,0\nhi\n{trailer}\n"),
                Some("size: 30x1  cursor: 0,0\nhi\n"),
            ),
            (
                format!("size: 30x+2  cursor: 0,0\nhi\n\n{trailer}"),
                Some("size: 30x+2  cursor: 0,0\nhi\n\n"),
            ),
            (
                format!("size: 30x1  cursor: 0,0\nhi\n\nstyles:\n(none)\n{trailer}\n\n"),
                Some("size: 30x1  cursor: 0,0\nhi\n\nstyles:\n(none)\n"),
            ),
            // No header: left for `Screen::parse` to refuse.
            (format!("not a header\n\n\n{trailer}"), None),
        ] {
            let expected = kept.unwrap_or(&text);
            assert_eq!(strip_inspect_trailer(&text), expected, "{text:?}");
        }
    }

    /// A write that fails removes the file this run made, under the name it
    /// was made with. Looking the name up again led through a link somebody
    /// had put there meanwhile, and deleted the file it pointed at.
    #[cfg(unix)]
    #[test]
    fn a_failed_write_never_leads_to_what_somebody_linked_there_meanwhile() {
        let dir = std::env::temp_dir().join(format!("termlens-swapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (out, other) = (dir.join("out.svg"), dir.join("other"));
        std::fs::write(&other, "kept").unwrap();
        let written = super::write_out(&out, &|_| {
            std::fs::remove_file(&out)?;
            std::os::unix::fs::symlink(&other, &out)?;
            Err(std::io::ErrorKind::StorageFull.into())
        });
        let after = std::fs::read_to_string(&other);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(written.is_err());
        assert_eq!(after.expect("the other file is there"), "kept");
    }
}
