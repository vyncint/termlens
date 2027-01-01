//! One running xterm, asked for its picture of one stream after another.

use std::io::{self, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::ask::{self, Answer, END, FIRST_QUESTION};
use crate::generate::Size;
use crate::picture::{as_drawn, Cell, History, Picture};
use crate::relay::{self, LAST_QUESTION};
use crate::stream::{is_open, is_text, Stream};

/// How long a program may take to start and to report.
const START: Duration = Duration::from_secs(30);

/// Before the first printed row: a stream can have printed something of its
/// own. A control that no row can hold, and so is the next one.
const PRINT_START: char = '\x1d';
/// After each printed row.
const ROW_END: char = '\x1e';
/// After everything a stream has printed. xterm hands its printer what it
/// has only at a line end or at this one.
const PRINT_END: u8 = b'\x0c';

/// What xterm calls its window when a program gave it no title, or an empty
/// one.
const NO_TITLE: &str = "xterm";

/// What makes xterm answer, and nothing else.
const SETTINGS: [(&str, &str); 11] = [
    // Reading the screen back is off by default, since any program could do
    // it. So everything is on that the second line does not name. All xterms
    // here share one clipboard, and a question about what another one has put
    // there is answered late: after the last answer.
    ("allowWindowOps", "false"),
    ("disallowedWindowOps", "GetSelection,SetSelection"),
    // Colours as the program names them. Otherwise a bold red is stored as
    // the bright red, which is a choice of colours like a palette.
    ("boldColors", "false"),
    // All the marks on one character that it can keep. termlens keeps more.
    ("combiningChars", "5"),
    ("bellOnReset", "false"),
    ("scrollBar", "false"),
    // As many rows as termlens keeps.
    ("saveLines", "1000"),
    // Text only, and a wrapped row without its line end.
    ("printAttributes", "0"),
    ("printerNewLine", "false"),
    ("printerFormFeed", "false"),
    ("printerAutoClose", "false"),
];

/// Makes xterm carry out a scroll that it has put off, and nothing else. By
/// default it waits with one until more of them have come ("jump scroll").
/// Text written in the meantime can leave half a wide character behind, and
/// the row is missing in the history when the screen is switched first. So
/// what it shows would depend on how fast the output arrives. This turns the
/// slow scroll on and off again.
const SETTLE: &[u8] = b"\x1b[?4h\x1b[?4l";

/// `stream` with [`SETTLE`] wherever a scroll can have been put off.
fn settled(stream: &Stream) -> Vec<u8> {
    // One that lost a piece can be cut in the middle of a sequence.
    let stream = Stream::cut(&stream.bytes());
    let mut out = Vec::new();
    let mut before: &[u8] = b"";
    for (at, piece) in stream.0.iter().enumerate() {
        // A sequence that was broken off is nothing to a REP behind it.
        let whole = stream.0[at..].iter().find(|piece| !is_open(piece));
        let repeats = whole.is_some_and(|p| p.starts_with(b"\x1b[") && p.ends_with(b"b"));
        let shifts = matches!(before, b"\x1bN" | b"\x1bO");
        let apart = !(is_text(before) && is_text(piece))
            // REP goes by what came just before it, and a single shift is
            // for the next character.
            && !repeats
            && !shifts
            // An escape ends what was open, in both terminals alike.
            && (!is_open(before) || piece.starts_with(b"\x1b"));
        if !before.is_empty() && apart {
            out.extend_from_slice(SETTLE);
        }
        out.extend_from_slice(piece);
        before = piece;
    }
    out
}

/// An xterm that ends when nothing holds it any more.
struct Running {
    child: Child,
    /// Where its standard error goes.
    log: PathBuf,
}

impl Running {
    /// How it ended and what it said, if it has ended.
    fn ended(&mut self) -> io::Result<Option<String>> {
        let status = self.child.try_wait()?;
        Ok(status.map(|status| format!("xterm ended ({status}). {}", self.said())))
    }

    fn said(&self) -> String {
        let said = std::fs::read(&self.log).unwrap_or_default();
        format!("It said: {:?}", String::from_utf8_lossy(&said).trim_end())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct Xterm {
    running: Running,
    relay: UnixStream,
    printer: UnixStream,
    size: Size,
}

impl Xterm {
    /// Starts an xterm of this size. Its sockets go into `dir`, under `name`.
    pub(crate) fn start(itself: &Path, dir: &Path, name: &str, size: Size) -> io::Result<Self> {
        let Size { cols, rows } = size;
        let socket = |what: &str| -> io::Result<(PathBuf, UnixListener)> {
            let path = dir.join(format!("{name}-{cols}x{rows}.{what}"));
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path)?;
            Ok((path, listener))
        };
        let (relay_path, relay) = socket("relay")?;
        let (printer_path, printer) = socket("printer")?;
        let log = dir.join(format!("{name}-{cols}x{rows}.log"));

        let mut command = Command::new("xterm");
        command.arg("-geometry").arg(format!("{cols}x{rows}"));
        for (setting, value) in SETTINGS {
            command
                .arg("-xrm")
                .arg(format!("XTerm.VT100.{setting}: {value}"));
        }
        command
            .arg("-xrm")
            // Without quotes around the paths: xterm looks for a program of
            // that very name, and prints nothing when there is none.
            .arg(format!(
                "XTerm.VT100.printerCommand: {} --printer {}",
                itself.display(),
                printer_path.display()
            ))
            .arg("-e")
            .arg(itself)
            .arg("--relay")
            .arg(&relay_path)
            // What decides that it runs in UTF-8 mode.
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log)?);
        let child = command
            .spawn()
            .map_err(|e| io::Error::other(format!("cannot start xterm: {e}")))?;
        let mut running = Running { child, log };
        let mut relay = accept(&relay, &mut running, "the program inside xterm")?;
        // The printer starts with the first thing printed.
        relay::exchange(
            &mut relay,
            &[
                b"\x1b[5i".as_slice(),
                &[PRINT_END],
                b"\x1b[4i",
                LAST_QUESTION,
            ]
            .concat(),
            || Ok(()),
        )?;
        let printer = accept(&printer, &mut running, "xterm's printer")?;
        let mut xterm = Self {
            running,
            relay,
            printer,
            size,
        };
        xterm.printed()?;
        Ok(xterm)
    }

    /// What xterm shows after `stream`, as if it had just been started.
    pub(crate) fn show(&mut self, stream: &Stream) -> io::Result<Picture> {
        let bytes = [
            CLEAN,
            &settled(stream),
            END,
            PRINTER_OFF,
            SETTLE,
            FIRST_QUESTION,
            &self.questions(),
            LAST_QUESTION,
        ]
        .concat();
        let answer = relay::exchange(&mut self.relay, &bytes, || Ok(()));
        let answer = answer.map_err(|e| self.why(e))?;
        let printed = self.printed().map_err(|e| self.why(e))?;
        self.picture(&answer, &printed)
            .map_err(|says| io::Error::other(format!("xterm's answers do not read: {says}")))
    }

    /// `error`, or what it comes from when xterm itself has ended.
    fn why(&mut self, error: io::Error) -> io::Error {
        // The program inside it is gone a little before it is.
        for _ in 0..100 {
            if let Ok(Some(ended)) = self.running.ended() {
                return io::Error::new(error.kind(), ended);
            }
            thread::sleep(Duration::from_millis(1));
        }
        error
    }

    /// Everything printed up to [`PRINT_END`].
    fn printed(&mut self) -> io::Result<String> {
        self.printer.set_read_timeout(Some(relay::PATIENCE))?;
        let mut out = Vec::new();
        let mut buffer = [0; 16 * 1024];
        while !out.ends_with(&[PRINT_END]) {
            match self.printer.read(&mut buffer)? {
                0 => return Err(io::Error::other("xterm's printer ended")),
                n => out.extend_from_slice(&buffer[..n]),
            }
        }
        out.pop();
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn questions(&self) -> Vec<u8> {
        let mut out = ask::common_questions();
        // The cursor's place and its pending wrap, its shape, the title.
        out.extend_from_slice(b"\x1b[1$w\x1bP$q q\x1b\\\x1b[21t");
        // Sums that are the character alone, in 16 bits. Then no margins and
        // no origin mode, which rectangles are counted from. That moves the
        // cursor, which has been asked about.
        out.extend_from_slice(b"\x1b[23#y\x1b[?6l\x1b[r");
        let mut which = 0;
        for row in 1..=self.size.rows {
            for col in 1..=self.size.cols {
                let cell = format!("{row};{col};{row};{col}");
                out.extend_from_slice(format!("\x1b[{which};1;{cell}*y\x1b[{cell}#|").as_bytes());
                which += 1;
            }
        }
        // Each row on the printer, and then all pages: the history and the
        // screen. What is between `CSI 5 i` and `CSI 4 i` goes there as it is.
        out.extend_from_slice(format!("\x1b[5i{PRINT_START}\x1b[4i").as_bytes());
        for row in 1..=self.size.rows {
            out.extend_from_slice(format!("\x1b[{row}H\x1b[?1i\x1b[5i{ROW_END}\x1b[4i").as_bytes());
        }
        out.extend_from_slice(b"\x1b[?11i\x1b[5i");
        out.push(PRINT_END);
        out.extend_from_slice(b"\x1b[4i");
        out
    }

    fn picture(&self, answer: &[u8], printed: &str) -> Result<Picture, String> {
        let answers = ask::answers(answer)?;
        let Size { cols, rows } = self.size;
        let count = usize::from(cols) * usize::from(rows);
        let mut codes = vec![None; count];
        let mut looks = Vec::with_capacity(count);
        let mut cursor = None;
        let mut shape = None;
        let mut title = String::new();
        for answer in &answers {
            match answer {
                Answer::Sum(which, sum) => {
                    *codes.get_mut(*which).ok_or("a sum nobody asked for")? = Some(*sum);
                }
                Answer::Look(look) => looks.push(*look),
                Answer::Cursor(row, col, _) => cursor = Some((*row, *col)),
                Answer::Status(status) => {
                    shape = status.strip_suffix(" q").and_then(|s| s.parse().ok());
                }
                Answer::Title(text) if text == NO_TITLE => {}
                Answer::Title(text) => title.clone_from(text),
                Answer::Position(..) | Answer::Mode(..) => {}
            }
        }
        if looks.len() != count {
            return Err(format!("{} looks for {count} cells", looks.len()));
        }
        let cells = codes
            .into_iter()
            .zip(looks)
            .map(|(code, look)| code.map(|code| Cell { code, look }))
            .collect::<Option<Vec<Cell>>>()
            .ok_or("a cell without its sum")?;

        let printed = Printed::read(printed, rows)?;
        let modes = ask::modes(&answers);
        let history = if modes.get("?1049").copied().unwrap_or(false) {
            History::Unknown
        } else {
            History::Printed(as_drawn(printed.history()?))
        };
        Ok(Picture {
            cols,
            rows,
            cells,
            lines: printed.lines,
            wrapped: printed.wrapped,
            history,
            cursor: cursor.ok_or("no answer to the cursor report")?,
            reported: ask::position(&answers)?,
            modes,
            shape: shape.ok_or("no answer about the cursor's shape")?,
            title,
            panicked: None,
        })
    }
}

/// What xterm printed: each row of the screen, and then all pages, which are
/// the history and the screen once more.
struct Printed<'a> {
    lines: Vec<String>,
    /// Whether a row goes on in the next one. Such a row has no line end.
    wrapped: Vec<bool>,
    /// The rows of the screen as the pages end with them.
    screen: String,
    pages: &'a str,
}

impl<'a> Printed<'a> {
    fn read(all: &'a str, rows: u16) -> Result<Self, &'static str> {
        let (_, all) = all.rsplit_once(PRINT_START).ok_or("nothing was printed")?;
        let mut parts = all.split(ROW_END);
        let mut out = Self {
            lines: Vec::new(),
            wrapped: Vec::new(),
            screen: String::new(),
            pages: "",
        };
        for row in 1..=rows {
            let printed = parts.next().ok_or("a row that was not printed")?;
            let text = printed.strip_suffix('\n');
            out.wrapped.push(text.is_none());
            let text = text.unwrap_or(printed);
            out.lines
                .push(as_drawn(text).trim_end_matches(' ').to_owned());
            // The pages have no line end after their last row.
            out.screen
                .push_str(if row == rows { text } else { printed });
        }
        out.pages = parts.next().ok_or("no pages were printed")?;
        Ok(out)
    }

    fn history(&self) -> Result<&'a str, &'static str> {
        self.pages
            .strip_suffix(self.screen.as_str())
            .ok_or("the pages do not end with the screen's rows")
    }
}

/// Ends the mode in which xterm hands everything to its printer, and so the
/// questions too. A stream can have switched it on, since xterm reads
/// `CSI 5 é` as `CSI 5 i`.
const PRINTER_OFF: &[u8] = b"\x1b[4i";

/// Makes a used xterm like a new one. A full reset (`ESC c`) leaves three
/// things: the cursor that was saved on the alternate screen, what is drawn
/// there, and the title.
///
/// First it asks for UTF-8 (`ESC % G`). This xterm reads that already, and
/// takes the first request in its life for a change all the same: it forgets
/// the character sets. So a stream with one would differ once and never again.
const CLEAN: &[u8] = b"\x18\x1b%G\x1bc\x1b[?47h\x1b[2J\x1b7\x1b[?47l\x1b]2;\x1b\\\x1bc";

/// The connection of a program that `xterm` starts.
fn accept(from: &UnixListener, xterm: &mut Running, who: &str) -> io::Result<UnixStream> {
    from.set_nonblocking(true)?;
    let until = Instant::now() + START;
    loop {
        match from.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        if let Some(ended) = xterm.ended()? {
            return Err(io::Error::other(format!("{who} did not report: {ended}")));
        }
        if Instant::now() > until {
            let (seconds, said) = (START.as_secs(), xterm.said());
            return Err(io::Error::other(format!(
                "{who} did not report within {seconds} s. {said}"
            )));
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_xterm_that_ends_says_how_and_why() {
        let log = std::env::temp_dir().join(format!("xterm-compare-log-{}", std::process::id()));
        let child = Command::new("sh")
            .args(["-c", "echo no display >&2; exit 3"])
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut running = Running { child, log };
        running.child.wait().unwrap();
        let ended = running.ended().unwrap().unwrap();
        std::fs::remove_file(&running.log).unwrap();
        assert_eq!(
            ended,
            "xterm ended (exit status: 3). It said: \"no display\""
        );
    }

    #[test]
    fn xterm_is_made_to_scroll_between_the_pieces_where_that_changes_nothing() {
        let quoted = |text: &str| {
            let bytes = settled(&Stream::read(text).unwrap());
            let text = crate::stream::quoted(&bytes);
            text.replace(&crate::stream::quoted(SETTLE), "|")
        };
        assert_eq!(quoted(r"ab\n\033[La漢"), r"ab|\n|\033[L|a漢");
        assert_eq!(quoted(r"a\033[3bb"), r"a\033[3b|b");
        assert_eq!(quoted(r"\033Nqq\016"), r"\033Nqq|\016");
        // A control inside a sequence does not end it.
        assert_eq!(quoted(r"\033\rMa"), r"\033\rM|a");
        assert_eq!(quoted(r"\033[3\033[K"), r"\033[3|\033[K");
        // One that is broken off does not come between a character and its REP.
        assert_eq!(quoted(r"a\033[3\033[b"), r"a\033[3\033[b");
        assert_eq!(quoted(r"a\033[3\033[Kb"), r"a|\033[3|\033[K|b");
        assert_eq!(quoted("a"), "a");
        // However the stream is cut: this is a REP.
        let cut = Stream(vec![b"a".to_vec(), b"\x1b[3".to_vec(), b"b".to_vec()]);
        assert_eq!(settled(&cut), b"a\x1b[3b");
    }

    #[test]
    fn the_rows_and_the_history_are_read_from_what_xterm_prints() {
        let read = |all: &str| {
            let all = all.replace('{', "\x1d").replace('|', "\x1e");
            let printed = Printed::read(&all, 2).map_err(str::to_owned)?;
            let history = printed.history()?.to_owned();
            Ok::<_, String>((printed.lines, printed.wrapped, history))
        };
        let (lines, wrapped, history) = read("junk{ab |c\n|old\nab c").unwrap();
        assert_eq!(lines, ["ab", "c"]);
        assert_eq!(wrapped, [true, false]);
        assert_eq!(history, "old\n");
        // Nothing is drawn in the last row, and it is flagged as wrapped: the
        // line end before it belongs to the row above.
        let (lines, wrapped, history) = read("{Y\n||old\nY\n").unwrap();
        assert_eq!(lines, ["Y", ""]);
        assert_eq!(wrapped, [false, true]);
        assert_eq!(history, "old\n");
        for (wrong, says) in [
            ("ab\n|c\n|abc", "nothing was printed"),
            ("{ab\n", "a row that was not printed"),
            ("{ab\n|c\n", "no pages were printed"),
            ("{ab\n|c\n|abd", "do not end with"),
        ] {
            let error = read(wrong).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }
}
