//! What the PTY layer forwards, byte for byte, what it says for itself, and
//! how long it takes. A diagnostic, not a test.
//!
//! On Unix a PTY is a pipe with a line discipline: what the child writes is
//! what the master reads. On Windows a console stands between, and there are
//! two. Windows' own renders the child's output into a screen of its own and
//! re-emits *that*, so the sequences arriving at termlens's emulator are
//! whatever it chose to say, not what the application wrote. Microsoft's
//! newer one passes the output on. Which sequences survive decides which
//! features termlens can honestly claim there: the query responder,
//! `wait_frame`, graphics, links, character sets (#149, step 3; #978).
//!
//! Nobody working on this crate has a Windows machine, so the questions are
//! asked all at once and answered by a CI run: `.github/workflows/windows.yml`
//! runs this with `--ignored --nocapture`, on both consoles, and keeps the
//! output. On Unix the same probe prints every sequence forwarded verbatim,
//! which is what makes it possible to develop and trust the probe itself
//! without Windows.
//!
//! Each case writes the bytes to a file and has the platform's own file
//! printer (`cat`, or `cmd /d /c type`) send them through the PTY: nothing
//! between the bytes and the console but a program every install has, and
//! no shell quoting to decode. The verdict per case is whether the exact
//! sent bytes appear somewhere in what the master read.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

mod common;

struct Case {
    name: &'static str,
    /// What the feature needs to survive the round trip.
    why: &'static str,
    bytes: &'static [u8],
}

const CASES: &[Case] = &[
    Case {
        name: "plain text",
        why: "control: a case that cannot fail",
        bytes: b"hello",
    },
    Case {
        name: "SGR bold red",
        why: "style assertions",
        bytes: b"\x1b[1;31mred\x1b[0m",
    },
    Case {
        name: "DECSET 2026 frame",
        why: "wait_frame: a frame is the bracket, not the bytes inside it",
        bytes: b"\x1b[?2026hframe\x1b[?2026l",
    },
    Case {
        name: "DA1 query",
        why: "the query responder: absent here means ConPTY answered it itself",
        bytes: b"\x1b[c",
    },
    Case {
        name: "DSR 6 cursor position",
        why: "the query responder",
        bytes: b"\x1b[6n",
    },
    Case {
        name: "OSC 11 background query",
        why: "background_rgb reaches the child only if this reaches us",
        bytes: b"\x1b]11;?\x07",
    },
    Case {
        name: "XTGETTCAP TN",
        why: "the terminfo name reply",
        bytes: b"\x1bP+q544e\x1b\\",
    },
    Case {
        name: "OSC 8 hyperlink",
        why: "Screen::links",
        bytes: b"\x1b]8;;http://example.invalid\x1b\\label\x1b]8;;\x1b\\",
    },
    Case {
        name: "OSC 52 clipboard write",
        why: "Screen::clipboard",
        bytes: b"\x1b]52;c;aGVsbG8=\x07",
    },
    Case {
        name: "OSC 2 title",
        why: "Screen::title",
        bytes: b"\x1b]2;a title\x07",
    },
    Case {
        name: "DEC Special Graphics",
        why: "charset translation: box-drawing via ESC ( 0",
        bytes: b"\x1b(0lqk\x1b(B",
    },
    Case {
        name: "mouse tracking + SGR encoding",
        why: "Screen::mouse_modes",
        bytes: b"\x1b[?1000h\x1b[?1006h\x1b[?1006l\x1b[?1000l",
    },
    Case {
        name: "bracketed paste",
        why: "paste() wraps only when the child asked",
        bytes: b"\x1b[?2004h\x1b[?2004l",
    },
    Case {
        name: "focus reporting",
        why: "focus events",
        bytes: b"\x1b[?1004h\x1b[?1004l",
    },
    Case {
        name: "cursor shape DECSCUSR",
        why: "Screen::cursor_shape",
        bytes: b"\x1b[2 q",
    },
    Case {
        name: "kitty graphics",
        why: "GraphicsPayload: a 1x1 RGB transmit-and-display",
        bytes: b"\x1b_Ga=T,f=24,s=1,v=1;AAAA\x1b\\",
    },
    Case {
        name: "sixel",
        why: "GraphicsPayload",
        bytes: b"\x1bPq#0;2;0;0;0#0~-\x1b\\",
    },
    Case {
        name: "HTS then TBC 3",
        why: "tab stops (#262)",
        bytes: b"\x1bH\x1b[3g",
    },
    Case {
        name: "alternate screen",
        why: "the mode termlens reports",
        bytes: b"\x1b[?1049hinside\x1b[?1049l",
    },
    Case {
        name: "bell",
        why: "Screen::bells",
        bytes: b"\x07",
    },
    Case {
        name: "tab",
        why: "HT reaches the emulator as HT, not as spaces",
        bytes: b"a\tb",
    },
];

/// One temp file per case per process, so parallel probes never share one.
static SEQ: AtomicUsize = AtomicUsize::new(0);

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Every byte visibly: ESC as `\e`, other controls as `\xNN`, printable
/// ASCII as itself. Non-ASCII is escaped too — the verdict is about bytes.
fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0x1b => out.push_str("\\e"),
            0x20..=0x7e if b != b'\\' => out.push(b as char),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out
}

/// How long one case may take before it is reported as hung rather than
/// waited on. A file printer is done in milliseconds; a console that is
/// waiting for something it was never told is the finding, not a reason
/// to lose the rest of the table.
const CASE_DEADLINE: Duration = Duration::from_secs(20);

/// What a terminal says to `CSI 6 n`: the cursor is at row 1, column 1.
///
/// ConPTY is created with `PSEUDOCONSOLE_INHERIT_CURSOR`, and a console so
/// created asks its host terminal where the cursor is before it starts the
/// child — and waits. termlens's responder answers that query as it would
/// any other, which is why the real harness runs; a probe that only reads
/// would hang on its first case, and the first run of it did. Answered
/// here for the same reason a terminal answers it: because something is
/// waiting on it.
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// What a terminal says to `CSI c`. The newer console asks that too before it
/// starts the child, and waits up to a second for the answer.
const DEVICE_REPLY: &[u8] = b"\x1b[?62;22c";
const DEVICE_QUERY: &[u8] = b"\x1b[c";

/// Answer each question in `out` that has no answer yet, whoever asked: the
/// console at its start, or a child whose question was forwarded, which is
/// itself a verdict. `answered` counts the answers given so far.
fn answer(out: &[u8], answered: &mut [usize; 2], writer: &mut dyn Write) -> io::Result<()> {
    let questions = [(CURSOR_QUERY, CURSOR_REPLY), (DEVICE_QUERY, DEVICE_REPLY)];
    for ((question, reply), answered) in questions.into_iter().zip(answered) {
        while *answered < count(out, question) {
            writer.write_all(reply)?;
            writer.flush()?;
            *answered += 1;
        }
    }
    Ok(())
}

/// Spawn `cmd`, read the master until it closes, and return every byte.
///
/// The master is closed only after the child has exited and had a moment
/// to be flushed: on Unix the reader then sees EOF or `EIO`; on Windows
/// closing the pseudoconsole is what ends the output pipe. The reader
/// thread is joined rather than abandoned so nothing outlives the case.
fn through_pty(mut cmd: CommandBuilder) -> io::Result<Vec<u8>> {
    let pty = native_pty_system();
    let pair = pty
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(other)?;
    let mut reader = pair.master.try_clone_reader().map_err(other)?;
    let mut writer = pair.master.take_writer().map_err(other)?;
    let collector = thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        let mut answered = [0; 2];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
            // A child that is gone reads no answer.
            let _ = answer(&out, &mut answered, &mut writer);
        }
        out
    });
    cmd.env("TERM", "xterm-256color");
    let mut child = pair.slave.spawn_command(cmd).map_err(other)?;
    drop(pair.slave);
    child.wait()?;
    // A drain window, and not a wait on a condition: this file is a
    // diagnostic (see its header), talking to a raw PTY with none of the
    // crate's waits. Under ConPTY the child exiting is not EOF, so bytes can
    // still be in flight after `wait()` returns, and the reader cannot see an
    // end until the master drops — which is the next line. CONTRIBUTING §3
    // names this file as the one other place a sleep is allowed.
    thread::sleep(Duration::from_millis(500));
    drop(pair.master);
    collector
        .join()
        .map_err(|_| io::Error::other("the reader thread panicked"))
}

/// The platform's own way to print a file, with no shell in between.
fn print_file(path: &PathBuf) -> CommandBuilder {
    let mut cmd = if cfg!(windows) {
        let mut c = CommandBuilder::new("cmd.exe");
        c.args(["/d", "/c", "type"]);
        c
    } else {
        CommandBuilder::new("cat")
    };
    cmd.arg(path);
    cmd
}

/// Run `f` on its own thread and give it [`CASE_DEADLINE`]. A case that
/// never comes back is reported, and its thread abandoned: this is a
/// diagnostic, and the table is worth more than a clean exit.
fn bounded<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<Option<T>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(CASE_DEADLINE) {
        Ok(result) => result.map(Some),
        Err(_) => Ok(None),
    }
}

/// `Some(bytes)` the master read, or `None` when the case hung.
fn probe(case: &'static Case) -> io::Result<Option<Vec<u8>>> {
    bounded(move || {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "termlens-conpty-probe-{}-{n}.bin",
            std::process::id()
        ));
        std::fs::write(&path, case.bytes)?;
        let result = through_pty(print_file(&path));
        let _ = std::fs::remove_file(&path);
        result
    })
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    count(haystack, needle) > 0
}

/// Prints, per sequence, whether the master read exactly what the child
/// wrote. Fails only when a probe cannot run at all — a verdict of "absent"
/// is a finding, not a failure.
#[test]
#[ignore = "diagnostic: prints what the PTY layer forwards; run with --ignored --nocapture"]
fn what_the_pty_layer_forwards() -> io::Result<()> {
    println!();
    println!(
        "conpty probe on {} {} — {} cases",
        std::env::consts::OS,
        std::env::consts::ARCH,
        CASES.len()
    );
    println!("verdict  case                             why");
    let mut forwarded = 0;
    let mut details = Vec::new();
    // What the console says of its own accord around five plain bytes. Both
    // ask where the cursor is, and the newer one what the terminal is, so a
    // question counts as forwarded only if it came once more than here.
    let control = probe(&CASES[0])?.unwrap_or_default();
    for (n, case) in CASES.iter().enumerate() {
        let own = if n == 0 {
            0
        } else {
            count(&control, case.bytes)
        };
        let (verdict, got) = match probe(case)? {
            None => ("HUNG", None),
            Some(got) if count(&got, case.bytes) > own => ("verbatim", Some(got)),
            Some(got) => ("ABSENT", Some(got)),
        };
        forwarded += usize::from(verdict == "verbatim");
        println!("{verdict:<8} {:<32} {}", case.name, case.why);
        // The control case is printed whatever its verdict: what the
        // console wraps around five plain bytes is the shape of everything
        // else it emits.
        if verdict != "verbatim" || case.name == "plain text" {
            let read = got
                .as_deref()
                .map_or_else(|| format!("(nothing within {CASE_DEADLINE:?})"), escape);
            details.push((case.name, escape(case.bytes), read));
        }
    }
    println!();
    println!("{forwarded}/{} forwarded verbatim", CASES.len());
    for (name, sent, read) in &details {
        println!();
        println!("[{name}]");
        println!("  sent: {sent}");
        println!("  read: {read}");
    }

    // The suite's other dependency on the host: whether a `sh` resolves at
    // all. Reported, not judged — #249 is what removes the dependency.
    println!();
    match bounded(|| {
        let mut sh = CommandBuilder::new("sh");
        sh.args(["-c", "echo sh-ok"]);
        through_pty(sh)
    }) {
        Ok(Some(out)) if contains(&out, b"sh-ok") => println!("sh: resolves and runs"),
        Ok(Some(out)) => println!("sh: spawned, but printed {}", escape(&out)),
        Ok(None) => println!("sh: spawned, then hung"),
        Err(e) => println!("sh: does not spawn ({e})"),
    }
    Ok(())
}

/// The reads of a terminal's output, each with the time it returned.
type Reads = Vec<(Instant, Vec<u8>)>;

/// A fixture on a raw PTY, with every read of its output timed.
struct Watched {
    began: Instant,
    master: Option<Box<dyn MasterPty + Send>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    reads: Arc<Mutex<Reads>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    reader: thread::JoinHandle<()>,
}

impl Watched {
    const COLS: u16 = 200;
    const ROWS: u16 = 60;

    fn start(steps: &[String]) -> io::Result<Self> {
        let mut cmd = CommandBuilder::new(common::fixture_bin("emit"));
        cmd.args(steps);
        // Only the console's questions, which come first.
        Self::program(cmd, 64)
    }

    /// Start `cmd`, and answer what is asked in the first `answered` bytes.
    fn program(cmd: CommandBuilder, answers: usize) -> io::Result<Self> {
        Self::sized(cmd, answers, Self::COLS, Self::ROWS)
    }

    fn sized(cmd: CommandBuilder, answers: usize, cols: u16, rows: u16) -> io::Result<Self> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).map_err(other)?;
        let mut output = pair.master.try_clone_reader().map_err(other)?;
        let writer = Arc::new(Mutex::new(pair.master.take_writer().map_err(other)?));
        let reads = Arc::new(Mutex::new(Reads::new()));
        let (to, types) = (Arc::clone(&reads), Arc::clone(&writer));
        let reader = thread::spawn(move || {
            // As much as termlens reads at once.
            let mut buf = [0u8; 8192];
            let (mut start, mut answered) = (Vec::new(), [0; 2]);
            while let Ok(n @ 1..) = output.read(&mut buf) {
                let read = (Instant::now(), buf[..n].to_vec());
                if start.len() < answers {
                    start.extend_from_slice(&read.1);
                    let mut writer = types.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = answer(&start, &mut answered, &mut **writer);
                }
                to.lock().unwrap_or_else(PoisonError::into_inner).push(read);
            }
        });
        let began = Instant::now();
        let child = pair.slave.spawn_command(cmd).map_err(other)?;
        Ok(Self {
            began,
            master: Some(pair.master),
            child,
            reads,
            writer,
            reader,
        })
    }

    fn so_far(&self) -> Reads {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What has come so far, which the next call leaves out.
    fn take(&self) -> Reads {
        std::mem::take(&mut *self.reads.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Wait until `text` has come `times` times.
    fn until(&self, text: &str, times: usize) -> io::Result<()> {
        let asked = Instant::now();
        // On a busy Windows Server 2022 one write takes half a second.
        while asked.elapsed() < CASE_DEADLINE * 9 {
            let all: Vec<u8> = self.so_far().into_iter().flat_map(|read| read.1).collect();
            if count(&all, text.as_bytes()) >= times {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err(other(format!("{text:?} did not come {times} times")))
    }

    fn type_in(&self, keys: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        writer.write_all(keys).and_then(|()| writer.flush())
    }

    /// Wait for the exit, see what comes after it, and close the terminal.
    /// Returns all the reads, when the program was gone, and when the
    /// terminal was closed.
    fn finish(mut self) -> io::Result<(Reads, Instant, Instant)> {
        self.child.wait()?;
        let gone = Instant::now();
        thread::sleep(Duration::from_millis(600));
        let closed = Instant::now();
        drop(self.writer);
        drop(self.master.take());
        self.reader
            .join()
            .map_err(|_| io::Error::other("the reader thread panicked"))?;
        let reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        Ok((reads.clone(), gone, closed))
    }
}

impl Watched {
    /// End the program, if it has not ended, and close the terminal.
    fn close(mut self) -> io::Result<()> {
        // It may be gone already.
        let _ = self.child.kill();
        self.child.wait()?;
        drop(self.writer);
        drop(self.master.take());
        self.reader
            .join()
            .map_err(|_| io::Error::other("the reader thread panicked"))
    }

    fn all(&self) -> Vec<u8> {
        self.so_far().into_iter().flat_map(|read| read.1).collect()
    }

    /// Whether `seen` holds of the output within `limit`, asked all the time.
    fn soon(&self, limit: Duration, seen: impl Fn(&[u8]) -> bool) -> bool {
        let asked = Instant::now();
        loop {
            if seen(&self.all()) {
                return true;
            }
            if asked.elapsed() > limit {
                return false;
            }
            thread::yield_now();
        }
    }
}

/// What became of something typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fate {
    /// The program had it at once.
    Taken,
    /// The program had it once another key was typed.
    Late,
    /// The program had the next key, and not this one.
    Lost,
    /// The program had neither.
    Stuck,
}

const SOON: Duration = Duration::from_secs(3);

/// `\e[?2026l` behind `text`: the frame that shows it is complete. Windows'
/// own console ends the frame first.
fn framed(all: &[u8], text: &str) -> bool {
    let Some(at) = all.windows(text.len()).rposition(|w| w == text.as_bytes()) else {
        return false;
    };
    cfg!(all(windows, not(newer_conpty))) || contains(&all[at..], b"\x1b[?2026l")
}

/// Type `key` into `form-echo`, `pause` after the frame that answers the
/// last of `sizes`.
fn key_into_a_form(key: &str, sizes: &[(u16, u16)], pause: Duration) -> io::Result<(Fate, String)> {
    let form = CommandBuilder::new(common::fixture_bin("form-echo"));
    let mut run = Watched::program(form, usize::MAX)?;
    if !run.soon(CASE_DEADLINE, |all| framed(all, "form-echo ready")) {
        return Err(other(format!("no form: {}", escape(&run.all()))));
    }
    let mut from = 0;
    for &(cols, rows) in sizes {
        from = run.all().len();
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let master = run.master.as_ref().expect("open until it is finished");
        master.resize(size).map_err(other)?;
        let text = format!("last: resize:{cols}x{rows}");
        if !run.soon(CASE_DEADLINE, |all| framed(all, &text)) {
            return Err(other(format!("no {text}: {}", escape(&run.all()[from..]))));
        }
    }
    let asked = Instant::now();
    while asked.elapsed() < pause {
        std::hint::spin_loop();
    }
    let typed = run.all().len();
    run.type_in(key.as_bytes())?;
    let quits = key.starts_with('\x1b');
    let gone = |run: &mut Watched, limit| -> io::Result<bool> {
        let asked = Instant::now();
        while asked.elapsed() < limit {
            if run.child.try_wait()?.is_some() {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(false)
    };
    let taken = if quits {
        gone(&mut run, SOON)?
    } else {
        run.soon(SOON, |all| contains(&all[typed..], b"input: x"))
    };
    let mut fate = Fate::Taken;
    if !taken {
        let before = run.all().len();
        run.type_in(b"y")?;
        let heard = run.soon(SOON, |all| contains(&all[before..], b"y"));
        let all = run.all();
        fate = if quits && gone(&mut run, Duration::from_millis(500))?
            || contains(&all[before..], b"xy")
        {
            Fate::Late
        } else if heard {
            Fate::Lost
        } else {
            Fate::Stuck
        };
    }
    let all = run.all();
    let wire = format!(
        "{} [typed] {}",
        escape(&all[from..typed]),
        escape(&all[typed..])
    );
    run.close()?;
    Ok((fate, wire))
}

/// The left button down, the right one too, a step to the side, and both up.
const REPORTS: [&str; 5] = [
    "\x1b[<0;5;3M",
    "\x1b[<2;6;3M",
    "\x1b[<32;7;3M",
    "\x1b[<2;7;3m",
    "\x1b[<0;7;3m",
];

const LETTERS: [&str; 5] = ["a", "b", "c", "d", "e"];

/// A program that reads as many bytes as `typed` has, and prints them.
fn reader(typed: &[&str]) -> Vec<String> {
    let bytes = typed.concat().len().to_string();
    steps(&[
        "--raw-mode",
        "--raw",
        r"\e[?1002h\e[?1006h",
        "LR ",
        "--read",
        &bytes,
        " all",
        "--wait",
    ])
}

/// What became of `typed`, if the program had all its bytes only once as
/// many `z` were typed behind them: lost if one of those stands in for it.
fn late_or_lost(shown: &str) -> Fate {
    if shown.contains('z') {
        Fate::Lost
    } else {
        Fate::Late
    }
}

/// Type `typed` into a program that reads all its bytes: in one write, or in
/// a write for each, so far `apart`.
fn into_a_reader(typed: &[&str], apart: Option<Duration>) -> io::Result<(Fate, String)> {
    let run = Watched::start(&reader(typed))?;
    run.until("LR", 1)?;
    match apart {
        None => run.type_in(typed.concat().as_bytes())?,
        Some(apart) => {
            for part in typed {
                run.type_in(part.as_bytes())?;
                let typed = Instant::now();
                while typed.elapsed() < apart {
                    std::hint::spin_loop();
                }
            }
        }
    }
    let mut fate = Fate::Taken;
    if !run.soon(SOON, |all| contains(all, b"all")) {
        run.type_in("z".repeat(typed.concat().len()).as_bytes())?;
        let heard = run.soon(SOON, |all| contains(all, b"all"));
        fate = if heard {
            late_or_lost(&escape(&run.all()))
        } else {
            Fate::Stuck
        };
    }
    let wire = escape(&run.all());
    run.close()?;
    Ok((fate, wire))
}

/// The same through termlens, a call for each.
fn into_a_reader_through_termlens(typed: &[&str]) -> io::Result<(Fate, String)> {
    let mut t = termlens::Terminal::builder()
        .size(80, 24)
        .timeout(SOON)
        .args(reader(typed))
        .spawn(common::fixture_bin("emit"))
        .map_err(other)?;
    t.wait_until(|s| s.contains("LR")).map_err(other)?;
    for part in typed {
        t.send_str(part).map_err(other)?;
    }
    let mut fate = Fate::Taken;
    if t.wait_until(|s| s.contains("all")).is_err() {
        let _ = t.send_str(&"z".repeat(typed.concat().len()));
        let heard = t.wait_until(|s| s.contains("all")).is_ok();
        fate = if heard {
            late_or_lost(&t.screen().row_text(0))
        } else {
            Fate::Stuck
        };
    }
    Ok((fate, t.screen().row_text(0).trim_end().to_owned()))
}

/// Letters through termlens, a call for each, into a program that reads
/// events and not text, as every program with crossterm does.
fn into_a_form_through_termlens(typed: &[&str]) -> io::Result<(Fate, String)> {
    let mut t = termlens::Terminal::builder()
        .size(80, 24)
        .timeout(SOON)
        .spawn(common::fixture_bin("form-echo"))
        .map_err(other)?;
    t.wait_until(|s| s.contains("submitted:")).map_err(other)?;
    for part in typed {
        t.send_str(part).map_err(other)?;
    }
    let all = format!("input: {}", typed.concat());
    let mut fate = Fate::Taken;
    if t.wait_until(|s| s.contains(&all)).is_err() {
        let _ = t.send_str("z");
        let heard = t.wait_until(|s| s.contains("last: char:z")).is_ok();
        fate = match (heard, t.screen().contains(&format!("{all}z"))) {
            (true, true) => Fate::Late,
            (true, false) => Fate::Lost,
            (false, _) => Fate::Stuck,
        };
    }
    Ok((fate, t.screen().row_text(1).trim_end().to_owned()))
}

/// The same key through termlens, as its tests type it.
fn key_through_termlens(sizes: &[(u16, u16)]) -> io::Result<(Fate, String)> {
    let mut t = termlens::Terminal::builder()
        .size(80, 24)
        .timeout(SOON)
        .spawn(common::fixture_bin("form-echo"))
        .map_err(other)?;
    let shown = |t: &mut termlens::Terminal, text: &str| -> io::Result<()> {
        if cfg!(all(windows, not(newer_conpty))) {
            t.wait_until(|s| s.contains(text)).map_err(other)?;
        } else {
            t.wait_frame(|s| s.contains(text)).map_err(other)?;
        }
        Ok(())
    };
    shown(&mut t, "form-echo ready")?;
    for &(cols, rows) in sizes {
        t.resize(cols, rows).map_err(other)?;
        shown(&mut t, &format!("last: resize:{cols}x{rows}"))?;
    }
    t.send(termlens::Key::Esc).map_err(other)?;
    if t.wait_exit().is_ok() {
        return Ok((Fate::Taken, String::new()));
    }
    let _ = t.send_str("y");
    let heard = t.wait_until(|s| s.contains("input: y")).is_ok();
    let gone = t.wait_exit().is_ok();
    let fate = match (gone, heard) {
        (true, _) => Fate::Late,
        (false, true) => Fate::Lost,
        (false, false) => Fate::Stuck,
    };
    let screen = t.screen();
    let seen = format!(
        "bracketed paste {}, {:?}, alternate screen {}\n{}",
        screen.bracketed_paste(),
        screen.mouse_modes(),
        screen.alternate_screen(),
        screen.text()
    );
    Ok((fate, seen))
}

/// Run `one` again and again for `time`, `at_a_time` of them together, and
/// print what became of what was typed, with the output of one that was taken
/// and of the first that were not.
fn fates(
    name: &str,
    at_a_time: usize,
    time: Duration,
    one: impl Fn() -> io::Result<(Fate, String)> + Sync,
) {
    let began = Instant::now();
    let all = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..at_a_time {
            scope.spawn(|| {
                while began.elapsed() < time {
                    let fate = one();
                    all.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(fate);
                }
            });
        }
    });
    let all = all.into_inner().unwrap_or_else(PoisonError::into_inner);
    let mut counts = std::collections::BTreeMap::new();
    for fate in &all {
        let key = match fate {
            Ok((fate, _)) => format!("{fate:?}").to_lowercase(),
            Err(_) => "no answer".to_owned(),
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    println!();
    println!("{name}, {at_a_time} at a time: {counts:?}");
    let taken = all.iter().flatten().find(|(fate, _)| *fate == Fate::Taken);
    if let Some((_, seen)) = taken.filter(|(_, seen)| !seen.is_empty()) {
        println!("  a good one: {seen}");
    }
    let missed = all
        .iter()
        .filter(|fate| !matches!(fate, Ok((Fate::Taken, _))));
    for fate in missed.take(3) {
        match fate {
            Ok((fate, seen)) => println!("  {fate:?}: {seen}"),
            Err(e) => println!("  {e}"),
        }
    }
}

/// For how long a scenario of typed input is tried again and again: one that
/// has gone wrong, and the ones to hold beside it.
const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_secs(5);

/// Prints what becomes of an Esc typed right behind the frame that answers a
/// resize, and behind a question of the console's own.
#[test]
#[ignore = "diagnostic: counts the keys that arrive; run with --ignored --nocapture"]
fn what_becomes_of_a_key_behind_a_resize() {
    const SIZES: &[(u16, u16)] = &[(60, 12), (40, 8), (100, 30)];
    println!();
    println!(
        "what becomes of a key behind a resize on {}",
        std::env::consts::OS
    );
    common::fixture_bin("form-echo");
    let none = Duration::ZERO;
    for at_a_time in [1, 4] {
        let resized = "Esc through termlens, behind three resizes";
        fates(resized, at_a_time, LONG, || key_through_termlens(SIZES));
        let still = "Esc through termlens, no resize";
        fates(still, at_a_time, SHORT, || key_through_termlens(&[]));
        fates("Esc behind three resizes", at_a_time, LONG, || {
            key_into_a_form("\x1b", SIZES, none)
        });
        fates(
            "Esc behind three resizes and 30 ms",
            at_a_time,
            SHORT,
            || key_into_a_form("\x1b", SIZES, Duration::from_millis(30)),
        );
        fates("Esc, no resize", at_a_time, SHORT, || {
            key_into_a_form("\x1b", &[], none)
        });
        fates(
            "Esc and a cursor report in one write",
            at_a_time,
            SHORT,
            || key_into_a_form("\x1b\x1b[1;1R", &[], none),
        );
        fates("x behind three resizes", at_a_time, SHORT, || {
            key_into_a_form("x", SIZES, none)
        });
    }
}

/// Prints what becomes of letters and of mouse reports that are typed one
/// right behind the other.
#[test]
#[ignore = "diagnostic: counts the keys that arrive; run with --ignored --nocapture"]
fn what_becomes_of_keys_typed_close_together() {
    println!();
    println!(
        "what becomes of keys typed close together on {}",
        std::env::consts::OS
    );
    common::fixture_bin("emit");
    for (what, typed) in [("letters", LETTERS), ("mouse reports", REPORTS)] {
        for at_a_time in [4, 16] {
            let name = format!("five {what} in one write");
            fates(&name, at_a_time, SHORT, || into_a_reader(&typed, None));
            for apart in [0, 100] {
                let name = format!("five {what}, a write for each, {apart} us apart");
                let apart = Duration::from_micros(apart);
                fates(&name, at_a_time, LONG / 2, || {
                    into_a_reader(&typed, Some(apart))
                });
            }
            let name = format!("five {what} through termlens, a call for each");
            fates(&name, at_a_time, LONG, || {
                into_a_reader_through_termlens(&typed)
            });
        }
    }
    common::fixture_bin("form-echo");
    for at_a_time in [4, 16] {
        let name = "five letters through termlens into crossterm, a call for each";
        fates(name, at_a_time, LONG, || {
            into_a_form_through_termlens(&LETTERS)
        });
    }
}

/// Prints which characters do not get from the keyboard to a program that
/// reads text, of the control characters from U+0080 to U+009F and a few
/// others. A mouse report in the UTF-8 encoding has them for a column or a
/// row from 96 to 127.
#[test]
#[ignore = "diagnostic: types control characters; run with --ignored --nocapture"]
fn what_becomes_of_typed_control_characters() -> io::Result<()> {
    println!();
    println!(
        "what becomes of typed control characters on {}",
        std::env::consts::OS
    );
    let program = steps(&["--raw-mode", "LR ", "--read-hex", "4", " all", "--wait"]);
    for typed in ('\u{80}'..='\u{a1}').chain(['\u{e9}', '\u{11b}']) {
        let run = Watched::start(&program)?;
        run.until("LR", 1)?;
        // The two z stand in for what does not arrive.
        run.type_in(format!("<{typed}>zz").as_bytes())?;
        let came = run.soon(SOON, |all| contains(all, b"all"));
        let all = escape(&run.all());
        let hex = all.split("LR ").nth(1).unwrap_or(&all);
        let bytes: String = format!("<{typed}>")
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let fate = match (came, all.contains(&bytes)) {
            (true, true) => "arrives".to_owned(),
            (true, false) => format!("does not: {hex}"),
            (false, _) => format!("stops the input: {hex}"),
        };
        println!("  U+{:04X} {fate}", u32::from(typed));
        run.close()?;
    }
    Ok(())
}

fn steps(steps: &[&str]) -> Vec<String> {
    steps.iter().map(|step| (*step).to_owned()).collect()
}

/// Something done with the mouse, and how a test writes it.
type Gesture = (
    &'static str,
    fn(&mut termlens::Terminal) -> termlens::Result<()>,
);

const GESTURES: [Gesture; 4] = [
    ("click(10, 5)", |t| t.click(10, 5)),
    ("drag(Left, 2, 2, 5, 2)", |t| {
        t.drag(termlens::MouseButton::Left, 2, 2, 5, 2)
    }),
    ("scroll(3, 2, Up)", |t| t.scroll(3, 2, termlens::Scroll::Up)),
    // What `click(10, 5)` sends, whatever the mode is.
    ("the same click with send_str", |t| {
        t.send_str("\x1b[<0;11;6M\x1b[<0;11;6m")
    }),
];

/// How long the console gets to hand on the last of what it has.
const SETTLED: Duration = Duration::from_millis(300);

/// Do each of [`GESTURES`], and print what `heard` says of it.
fn use_the_mouse(
    t: &mut termlens::Terminal,
    heard: impl Fn(&mut termlens::Terminal, usize) -> io::Result<String>,
) -> io::Result<()> {
    for (n, (name, gesture)) in GESTURES.iter().enumerate() {
        let done = match gesture(t) {
            Ok(()) => String::new(),
            Err(e) => {
                let text = e.to_string();
                format!("refused, {}; ", text.lines().next().unwrap_or_default())
            }
        };
        println!("  {name}: {done}the program hears [{}]", heard(t, n)?);
    }
    Ok(())
}

fn modes(s: &termlens::Screen) -> String {
    let all: Vec<_> = s.mouse_modes().iter().collect();
    format!("mouse_mode() {:?}, mouse_modes() {all:?}", s.mouse_mode())
}

/// A program that takes the mouse from crossterm, and so on Windows by
/// `SetConsoleMode`, not by a sequence.
fn the_mouse_of_crossterm(crash: bool) -> io::Result<()> {
    let mut t = termlens::Terminal::builder()
        .size(200, 24)
        .timeout(CASE_DEADLINE)
        .args(["--mouse"])
        .spawn(common::fixture_bin("form-echo"))
        .map_err(other)?;
    t.wait_until(|s| s.contains("heard:")).map_err(other)?;
    println!("  on: {}", modes(&t.wait_idle(SETTLED).map_err(other)?));
    if crash {
        t.send(termlens::Key::F(4)).map_err(other)?;
        t.wait_exit().map_err(other)?;
        println!("  crashed: {}", modes(&t.screen()));
        return Ok(());
    }
    let all = |t: &mut termlens::Terminal| -> io::Result<String> {
        let s = t.wait_idle(SETTLED).map_err(other)?;
        Ok(s.row_text(6).trim_end().to_owned())
    };
    let seen = std::cell::RefCell::new(all(&mut t)?);
    use_the_mouse(&mut t, |t, _| {
        let now = all(t)?;
        let before = seen.replace(now.clone());
        Ok(now.strip_prefix(&before).unwrap_or(&now).trim().to_owned())
    })?;
    t.send(termlens::Key::F(3)).map_err(other)?;
    t.wait_until(|s| s.contains("mouse: off")).map_err(other)?;
    println!(
        "  switched off: {}",
        modes(&t.wait_idle(SETTLED).map_err(other)?)
    );
    t.send(termlens::Key::Esc).map_err(other)?;
    t.wait_exit().map_err(other)?;
    println!("  ended: {}", modes(&t.screen()));
    Ok(())
}

/// A program that writes the modes itself. It reads its input as escape
/// sequences if it asked for that, and by the line if not.
fn the_mouse_by_sequences(first: &[&str], crash: bool) -> io::Result<()> {
    let mut program = steps(first);
    program.extend(steps(&["--csi", "?1000h", "--csi", "?1006h", "ready", NL]));
    if !crash {
        for _ in GESTURES {
            program.extend(steps(&["[", "--read-quiet", "64", "]", NL]));
        }
        program.extend(steps(&["--csi", "?1006l", "--csi", "?1000l", "off"]));
    }
    program.push("--wait".to_owned());
    let mut t = termlens::Terminal::builder()
        .size(200, 24)
        .timeout(CASE_DEADLINE)
        .args(program)
        .spawn(common::fixture_bin("emit"))
        .map_err(other)?;
    t.wait_until(|s| s.contains("ready")).map_err(other)?;
    println!("  on: {}", modes(&t.wait_idle(SETTLED).map_err(other)?));
    if !crash {
        use_the_mouse(&mut t, |t, n| {
            let row = u16::try_from(n + 1).map_err(other)?;
            let s = t
                .wait_until(|s| s.row_text(row).trim_end().ends_with(']'))
                .map_err(other)?;
            let heard = s.row_text(row);
            Ok(heard.trim_end().trim_matches(['[', ']']).to_owned())
        })?;
        t.wait_until(|s| s.contains("off")).map_err(other)?;
        println!(
            "  switched off: {}",
            modes(&t.wait_idle(SETTLED).map_err(other)?)
        );
    }
    t.send(termlens::Key::Enter).map_err(other)?;
    t.wait_exit().map_err(other)?;
    let how = if crash { "ended with it on" } else { "ended" };
    println!("  {how}: {}", modes(&t.screen()));
    Ok(())
}

const NL: &str = "NL";

/// Prints whether a test learns that a program has the mouse on, and whether
/// and how a click, a drag and the wheel reach it: a program with crossterm,
/// and one that writes the modes itself. Then the same on the wire.
#[test]
#[ignore = "diagnostic: uses the mouse; run with --ignored --nocapture"]
fn what_becomes_of_the_mouse() -> io::Result<()> {
    println!();
    println!("what becomes of the mouse on {}", std::env::consts::OS);
    for crash in [false, true] {
        println!();
        println!("[crossterm] form-echo --mouse");
        the_mouse_of_crossterm(crash)?;
    }
    // A line is all that such a program gets on Unix, and there is none.
    let by_the_line: &[&[&str]] = if cfg!(windows) { &[&[]] } else { &[] };
    for first in [&["--raw-mode"][..]].iter().chain(by_the_line) {
        for crash in [false, true] {
            println!();
            println!("[sequences] emit {first:?} --csi ?1000h --csi ?1006h");
            the_mouse_by_sequences(first, crash)?;
        }
    }

    // What the console makes of it, beside what the program writes.
    let form = || {
        let mut form = CommandBuilder::new(common::fixture_bin("form-echo"));
        form.arg("--mouse");
        form
    };
    for crash in [false, true] {
        println!();
        println!("[crossterm on the wire]");
        let run = Watched::program(form(), usize::MAX)?;
        if !run.soon(CASE_DEADLINE, |all| contains(all, b"heard:")) {
            return Err(other(format!("no form: {}", escape(&run.all()))));
        }
        thread::sleep(SETTLED);
        println!("  on: {}", mouse_sequences(&run.take()));
        if crash {
            run.type_in(b"\x1bOS")?;
        } else {
            run.type_in(b"\x1bOR")?;
            run.soon(CASE_DEADLINE, |all| contains(all, b"off"));
            thread::sleep(SETTLED);
            println!("  switched off: {}", mouse_sequences(&run.take()));
            run.type_in(b"\x1b")?;
        }
        let (reads, ..) = run.finish()?;
        let how = if crash { "crashed" } else { "ended" };
        println!("  {how}: {}", mouse_sequences(&reads));
    }
    for first in [&["--raw-mode"][..], &[]] {
        println!();
        println!("[sequences on the wire] emit {first:?}");
        let mut program = steps(first);
        program.extend(steps(&["a", "--sleep", "300ms", "--csi", "?1000h"]));
        program.extend(steps(&["--csi", "?1006h", "b", "--sleep", "300ms"]));
        program.extend(steps(&["--csi", "?1006l", "--csi", "?1000l", "c"]));
        let run = Watched::start(&program)?;
        for (text, name) in [("a", "not asked for"), ("b", "on"), ("c", "switched off")] {
            run.until(text, 1)?;
            thread::sleep(Duration::from_millis(150));
            println!("  {name}: {}", mouse_sequences(&run.take()));
        }
        let (reads, ..) = run.finish()?;
        println!("  ended: {}", mouse_sequences(&reads));
    }
    Ok(())
}

/// The sequences that switch private modes in `reads`, in order.
fn mouse_sequences(reads: &Reads) -> String {
    let all: Vec<u8> = reads.iter().flat_map(|read| read.1.clone()).collect();
    let mut found = Vec::new();
    for (at, _) in all.windows(3).enumerate().filter(|(_, w)| *w == b"\x1b[?") {
        let modes = &all[at + 3..];
        let end = modes
            .iter()
            .position(|byte| !byte.is_ascii_digit() && *byte != b';');
        if let Some(end) = end {
            found.push(escape(&all[at..at + 3 + end + 1]));
        }
    }
    found.join(" ")
}

/// The rows 1 and 2 of a list, of which `selected` is highlighted with `on`
/// and `off`, each with `spaces` behind its text, and `end` below them.
fn list_rows(
    selected: usize,
    border: &str,
    spaces: usize,
    (on, off): (&str, &str),
    end: &str,
) -> String {
    let row = |n: usize, text: &str| {
        let (mark, on, off) = if n == selected {
            (">", on, off)
        } else {
            (" ", "", "")
        };
        let at = n + 1;
        let spaces = " ".repeat(spaces);
        format!("\x1b[{at};1H{border}{on}{mark} {text}{spaces}{off}{border}")
    };
    format!("{}{}\x1b[5;1H{end}", row(1, "one"), row(2, "two"))
}

/// Prints what becomes of a row that is highlighted to its end, as a list
/// draws the selected one, and of the next one, once that is selected: the
/// bytes, and the styles that a test sees. And what becomes of a row that
/// loses most of its text, and has a highlight in front of that.
#[test]
#[ignore = "diagnostic: draws highlighted rows; run with --ignored --nocapture"]
fn what_becomes_of_a_highlighted_row() -> io::Result<()> {
    const REVERSE: (&str, &str) = ("\x1b[7m", "\x1b[27m");
    println!();
    println!(
        "what becomes of a highlighted row on {}",
        std::env::consts::OS
    );
    let mut cases = Vec::new();
    for (name, cols, border, spaces, on) in [
        ("up to the edge", 30, "", 25, REVERSE),
        ("up to a border at the edge", 30, "|", 23, REVERSE),
        ("wide, up to the edge", 50, "", 45, REVERSE),
        ("wide, up to a border", 50, "|", 43, REVERSE),
        ("wide, underlined", 50, "|", 43, ("\x1b[4m", "\x1b[24m")),
        ("wide, on red", 50, "|", 43, ("\x1b[41m", "\x1b[49m")),
    ] {
        let drawing = |selected, end| list_rows(selected, border, spaces, on, end);
        cases.push((name, cols, drawing(1, "drawn"), drawing(2, "moved")));
    }
    // As a library draws it that knows what is on the screen: the cells that
    // change, and not the border.
    for (name, spaces, (on, off)) in [
        ("only what changes, in reverse", 43, REVERSE),
        ("only what changes, underlined", 43, ("\x1b[4m", "\x1b[24m")),
        ("only what changes, on red", 43, ("\x1b[41m", "\x1b[49m")),
        ("only what changes, and half the row", 20, REVERSE),
    ] {
        let blank = " ".repeat(spaces);
        cases.push((
            name,
            50,
            list_rows(1, "|", 43, (on, off), "drawn"),
            format!("\x1b[2;2H  one{blank}\x1b[3;2H{on}> two{blank}{off}\x1b[5;1Hmoved"),
        ));
    }
    let long = "a row with a lot of text, nearly to the edge";
    cases.push((
        "the text behind a highlight goes",
        50,
        format!("\x1b[2;1H{long}\x1b[3;1H{long}\x1b[5;1Hdrawn"),
        "\x1b[2;1H\x1b[7m> one\x1b[27m\x1b[K\x1b[3;1H\x1b[7m> two\x1b[K\x1b[27m\x1b[5;1Hmoved"
            .to_owned(),
    ));
    for (name, cols, first, then) in cases {
        println!();
        println!("[{name}] {}", escape(first.as_bytes()));
        let program = steps(&[
            "--raw-mode",
            "--text",
            &first,
            "--wait",
            "--text",
            &then,
            "--wait",
        ]);
        let mut t = termlens::Terminal::builder()
            .size(cols, 6)
            .timeout(CASE_DEADLINE)
            .args(&program)
            .spawn(common::fixture_bin("emit"))
            .map_err(other)?;
        let mut cmd = CommandBuilder::new(common::fixture_bin("emit"));
        cmd.args(&program);
        let mut asked = Instant::now();
        let run = Watched::sized(cmd, 64, cols, 6)?;
        for end in ["drawn", "moved"] {
            t.wait_until(|s| s.contains(end)).map_err(other)?;
            let s = t.wait_idle(SETTLED).map_err(other)?;
            println!("  {end}");
            println!("    row 1: {:?}", s.row_text(1));
            println!("    row 2: {:?}", s.row_text(2));
            let styled = s.with_styles().to_string();
            for styles in styled.lines().skip_while(|line| *line != "styles:").skip(1) {
                println!("    style of row {styles}");
            }
            run.until(end, 1)?;
            thread::sleep(SETTLED);
            for (at, read) in run.take() {
                let ms = at.duration_since(asked).as_secs_f64() * 1e3;
                println!("    after {ms:.1} ms: {}", escape(&read));
            }
            t.send(termlens::Key::Enter).map_err(other)?;
            asked = Instant::now();
            run.type_in(b"\r")?;
        }
        run.close()?;
    }
    Ok(())
}

/// Prints what comes besides what the program writes, and when: at the
/// start, behind a reset, after the exit and as the terminal closes.
#[test]
#[ignore = "diagnostic: prints what the console says for itself; run with --ignored --nocapture"]
fn what_the_console_says_for_itself() -> io::Result<()> {
    const OWN: &[(&str, &[&str])] = &[
        ("a program that writes nothing", &["--sleep", "200ms"]),
        (
            "focus reports on, off",
            &["--csi", "?1004h", "a", "--csi", "?1004l", "b"],
        ),
        (
            "win32 input on, off",
            &["--csi", "?9001h", "a", "--csi", "?9001l", "b"],
        ),
        ("a hard reset", &["a", "--esc", "c", "b"]),
        ("a soft reset", &["a", "--csi", "!p", "b"]),
        ("a title first", &["--raw", r"\e]0;mine\a", "a"]),
        (
            "modes left on",
            &["--csi", "?1000h", "--csi", "?2004h", "a"],
        ),
        ("the alternate screen left on", &["--csi", "?1049h", "a"]),
        (
            "a resize, then the size asked for",
            &["a", "--wait", "--winsize", "b"],
        ),
    ];
    println!();
    println!(
        "what the console says for itself on {}",
        std::env::consts::OS
    );
    for (name, program) in OWN {
        println!();
        println!("[{name}] emit {}", program.join(" "));
        let run = Watched::start(&steps(program))?;
        if name.starts_with("a resize") {
            run.until("a", 1)?;
            let size = PtySize {
                rows: 30,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            };
            let master = run.master.as_ref().expect("open until it is finished");
            master.resize(size).map_err(other)?;
            thread::sleep(Duration::from_millis(100));
            run.type_in(b"\r")?;
        }
        let began = run.began;
        let (reads, gone, closed) = run.finish()?;
        let ms = |at: Instant| at.saturating_duration_since(began).as_secs_f64() * 1e3;
        let mut marks = vec![(gone, "-- the program is gone"), (closed, "-- closed")];
        for (at, bytes) in &reads {
            while marks.first().is_some_and(|(mark, _)| mark < at) {
                let (mark, text) = marks.remove(0);
                println!("  {:8.1} ms  {text}", ms(mark));
            }
            println!("  {:8.1} ms  {}", ms(*at), escape(bytes));
        }
        for (mark, text) in marks {
            println!("  {:8.1} ms  {text}", ms(mark));
        }
    }
    Ok(())
}

/// How `times` are spread, and how many are longer than a few limits.
fn spread(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    let Some(longest) = times.last() else {
        return "none".to_owned();
    };
    let ms = |time: &Duration| time.as_secs_f64() * 1e3;
    let at = |share: f64| ms(&times[((times.len() - 1) as f64 * share) as usize]);
    let over: Vec<String> = [1, 2, 5, 10, 15, 20, 25, 35, 50, 100, 200]
        .iter()
        .map(|limit| {
            (
                limit,
                times.iter().filter(|t| t.as_millis() >= *limit).count(),
            )
        })
        .filter(|(_, n)| *n > 0)
        .map(|(limit, n)| format!("{n} of {limit} ms or more"))
        .collect();
    format!(
        "{} in all: half under {:.2} ms, 99 in 100 under {:.2}, the longest {:.2}; {}",
        times.len(),
        at(0.5),
        at(0.99),
        ms(longest),
        over.join(", ")
    )
}

/// The steps that draw a screen full of `letter`, in colours, with `end`
/// last, which is more than one read takes: in one write, or in one for each
/// row.
fn drawing(letter: char, end: &str, row_by_row: bool) -> Vec<String> {
    let cells = letter.to_string().repeat(10);
    let row = format!(r"\{{{} \e[31m{cells}\e[32m{cells}}}", Watched::COLS / 20);
    let mut rows: Vec<String> = (1..Watched::ROWS)
        .map(|n| format!(r"\e[{n};1H{row}"))
        .collect();
    rows.push(format!(r"\e[{};1H{end}", Watched::ROWS));
    if !row_by_row {
        rows = vec![rows.concat()];
    }
    rows.into_iter()
        .flat_map(|row| ["--raw".to_owned(), row])
        .collect()
}

/// Threads that keep the processors busy until this goes out of scope, which
/// is also when the measuring fails: whatever runs next finds none of them.
struct Busy {
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Busy {
    fn with(threads: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let spin = |stop: Arc<AtomicBool>| {
            move || {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            }
        };
        let threads = (0..threads)
            .map(|_| thread::spawn(spin(Arc::clone(&stop))))
            .collect();
        Self { stop, threads }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// The gaps between the reads of two drawings in turn, 60 ms apart: those
/// inside a drawing, and those between two. Watched for `time`.
fn gaps(row_by_row: bool, time: Duration) -> io::Result<(Vec<Duration>, Vec<Duration>)> {
    let mut program = steps(&["--loop"]);
    for letter in ['a', 'b'] {
        program.extend(drawing(letter, &format!("end-{letter}"), row_by_row));
        program.extend(steps(&["--sleep", "60ms"]));
    }
    let mut run = Watched::start(&program)?;
    run.until("end-b", 1)?;
    thread::sleep(time);
    let reads = run.so_far();
    run.child.kill()?;
    run.finish()?;
    // A gap is inside a drawing if some of it has come, and its end has not.
    let (mut inside, mut between) = (Vec::new(), Vec::new());
    let mut tail = Vec::new();
    for pair in reads.windows(2) {
        tail.extend_from_slice(&pair[0].1);
        if let Some(end) = tail.windows(4).rposition(|w| w == b"end-") {
            tail.drain(..end + 4);
        }
        let gap = pair[1].0 - pair[0].0;
        if contains(&tail, b"aaaa") || contains(&tail, b"bbbb") {
            inside.push(gap);
        } else {
            between.push(gap);
        }
    }
    Ok((inside, between))
}

/// How long a part that starts programs one after the other goes on, however
/// few it has seen by then.
const ENOUGH: Duration = Duration::from_secs(60);

/// What programs that draw a screen and exit at once show of the time it
/// takes.
#[derive(Default)]
struct Exits {
    /// From the start to the first byte, which is the console's own.
    first: Vec<Duration>,
    /// From the start to the first byte of the program's.
    text: Vec<Duration>,
    /// From the exit to the last byte.
    last: Vec<Duration>,
    /// How long nothing had come after the exit, each time more did.
    silent: Vec<Duration>,
    /// How many did not get their last words out.
    lost: usize,
}

impl Exits {
    /// Up to `runs` programs, four at a time, as tests run side by side. None
    /// is started after [`ENOUGH`]: on a busy Windows Server 2022 each takes
    /// seconds to start.
    fn of(runs: usize) -> io::Result<Self> {
        let began = Instant::now();
        let mut program = drawing('a', "end-a", false);
        program.push("last words".to_owned());
        let each = || -> io::Result<Self> {
            let mut exits = Self::default();
            for _ in 0..runs / 4 {
                if began.elapsed() > ENOUGH {
                    break;
                }
                exits.one(&program)?;
            }
            Ok(exits)
        };
        let all = thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(each)).collect();
            let joined = threads.into_iter().map(|thread| thread.join());
            joined.collect::<Vec<_>>()
        });
        let mut exits = Self::default();
        for one in all {
            let one = one.map_err(|_| io::Error::other("a measuring thread panicked"))??;
            exits.first.extend(one.first);
            exits.text.extend(one.text);
            exits.last.extend(one.last);
            exits.silent.extend(one.silent);
            exits.lost += one.lost;
        }
        Ok(exits)
    }

    fn one(&mut self, program: &[String]) -> io::Result<()> {
        let run = Watched::start(program)?;
        let began = run.began;
        let (reads, gone, closed) = run.finish()?;
        let reads: Reads = reads.into_iter().filter(|(at, _)| *at < closed).collect();
        self.first.extend(reads.first().map(|(at, _)| *at - began));
        let text = reads.iter().find(|(_, bytes)| contains(bytes, b"aaaa"));
        self.text.extend(text.map(|(at, _)| *at - began));
        let mut since = gone;
        for (at, _) in reads.iter().filter(|(at, _)| *at > gone) {
            self.silent.push(*at - since);
            since = *at;
        }
        self.last.push(since - gone);
        let all: Vec<u8> = reads.into_iter().flat_map(|read| read.1).collect();
        self.lost += usize::from(!contains(&all, b"words"));
        Ok(())
    }
}

/// How long after a program's write of a drawing had returned the end of that
/// was read, up to `times` times within [`ENOUGH`]. The program says by the
/// clock when that was. Zero where the end had been read by then.
fn behind_a_write(times: usize) -> io::Result<Vec<Duration>> {
    const SAID: &str = " o'clock";
    let mut program = steps(&["--raw-mode", "--loop"]);
    program.extend(drawing('a', "end-a ", false));
    program.extend(steps(&["--now", SAID, "--wait"]));
    let mut run = Watched::start(&program)?;
    let mut behind = Vec::new();
    for _ in 0..times {
        if run.began.elapsed() > ENOUGH {
            break;
        }
        run.until(SAID, 1)?;
        let (here, clock) = (Instant::now(), SystemTime::now());
        let mut all = Vec::new();
        let mut read = None;
        for (at, bytes) in run.take() {
            all.extend_from_slice(&bytes);
            if read.is_none() && contains(&all, b"end-a ") {
                read = Some(clock - here.duration_since(at));
            }
        }
        let said = String::from_utf8_lossy(&all);
        let returned = said
            .split(SAID)
            .next()
            .and_then(|said| said.rsplit(' ').next()?.parse().ok())
            .map(|micros| UNIX_EPOCH + Duration::from_micros(micros))
            .ok_or_else(|| other("the program did not say what time it was"))?;
        behind.extend(read.map(|read| read.duration_since(returned).unwrap_or_default()));
        run.type_in(b"\r")?;
    }
    run.child.kill()?;
    run.finish()?;
    Ok(behind)
}

/// Prints how long the gaps between the reads of one drawing are, how long
/// after the exit of a program the last of its output comes, and how long
/// after a write: on a quiet machine, and on one whose processors are all
/// busy, once and twice over. The times termlens allows for (`console.rs`)
/// rest on these figures.
#[test]
#[ignore = "diagnostic: measures how the console hands output on; run with --ignored --nocapture"]
fn how_long_the_console_takes() -> io::Result<()> {
    let processors = thread::available_parallelism().map_or(4, usize::from);
    println!();
    println!(
        "how long the console takes on {}, {processors} processors",
        std::env::consts::OS
    );
    common::fixture_bin("emit");
    for busy in [0, processors, processors * 2] {
        println!();
        println!("with {busy} busy threads");
        let _busy = Busy::with(busy);
        for row_by_row in [false, true] {
            let (inside, mut between) = gaps(row_by_row, Duration::from_secs(8))?;
            between.sort_unstable();
            let usual = between.get(between.len() / 2).copied().unwrap_or_default();
            let how = if row_by_row {
                "a write for each row"
            } else {
                "one write"
            };
            println!("  gaps inside a drawing ({how}): {}", spread(inside));
            println!("  gaps between two of them: half under {usual:.2?}");
        }
        let exits = Exits::of(200)?;
        println!(
            "  from the start to the first byte: {}",
            spread(exits.first)
        );
        println!(
            "  from the start to the program's first: {}",
            spread(exits.text)
        );
        println!("  from the exit to the last byte: {}", spread(exits.last));
        println!(
            "  silences after the exit that more followed: {}",
            spread(exits.silent)
        );
        println!("  programs whose last words did not come: {}", exits.lost);
        // Windows' own console draws it again, and when it gets to it.
        if cfg!(not(all(windows, not(newer_conpty)))) {
            let behind = spread(behind_a_write(200)?);
            println!("  from the return of a write to the last byte of it: {behind}");
        }
    }
    Ok(())
}
