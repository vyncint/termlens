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
use std::time::{Duration, Instant};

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

/// The `emit` fixture on a raw PTY, with every read of its output timed.
struct Watched {
    began: Instant,
    master: Option<Box<dyn MasterPty + Send>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    reads: Arc<Mutex<Reads>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    reader: thread::JoinHandle<()>,
}

impl Watched {
    const COLS: u16 = 120;
    const ROWS: u16 = 40;

    fn start(steps: &[String]) -> io::Result<Self> {
        let size = PtySize {
            rows: Self::ROWS,
            cols: Self::COLS,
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
                // Only the console's questions, which come first.
                if start.len() < 64 {
                    start.extend_from_slice(&read.1);
                    let mut writer = types.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = answer(&start, &mut answered, &mut **writer);
                }
                to.lock().unwrap_or_else(PoisonError::into_inner).push(read);
            }
        });
        let mut cmd = CommandBuilder::new(common::fixture_bin("emit"));
        cmd.args(steps);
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

    /// Wait until `text` has come `times` times.
    fn until(&self, text: &str, times: usize) -> io::Result<()> {
        let asked = Instant::now();
        while asked.elapsed() < CASE_DEADLINE {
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

fn steps(steps: &[&str]) -> Vec<String> {
    steps.iter().map(|step| (*step).to_owned()).collect()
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
/// last: in one write, or in one for each row.
fn drawing(letter: char, end: &str, row_by_row: bool) -> Vec<String> {
    let mut rows = vec![String::new(); usize::from(Watched::ROWS) - 1];
    for (n, row) in rows.iter_mut().enumerate() {
        row.push_str(&format!("\\e[{};1H", n + 1));
        for colour in 0..Watched::COLS / 10 {
            row.push_str(&format!("\\e[3{}m", colour % 8));
            row.extend([letter; 10]);
        }
    }
    rows.push(format!("\\e[{};1H{end}", Watched::ROWS));
    if !row_by_row {
        rows = vec![rows.concat()];
    }
    rows.into_iter()
        .flat_map(|row| ["--raw".to_owned(), row])
        .collect()
}

/// Prints how long the gaps between the reads of one drawing are, and how
/// long after the exit of a program the last of its output comes: on a quiet
/// machine, and on one whose processors are all busy twice over. The pauses
/// termlens allows for (`console.rs`) rest on these figures.
#[test]
#[ignore = "diagnostic: measures how the console hands output on; run with --ignored --nocapture"]
fn how_long_the_console_takes() -> io::Result<()> {
    const DRAWINGS: usize = 120;
    const RUNS: usize = 40;
    let processors = thread::available_parallelism().map_or(4, usize::from);
    println!();
    println!(
        "how long the console takes on {}, {processors} processors",
        std::env::consts::OS
    );
    common::fixture_bin("emit");
    for busy in [0, processors * 2] {
        println!();
        println!("with {busy} busy threads");
        let stop = Arc::new(AtomicBool::new(false));
        for _ in 0..busy {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        for row_by_row in [false, true] {
            let mut program = steps(&["--loop"]);
            for letter in ['a', 'b'] {
                program.extend(drawing(letter, &format!("end-{letter}"), row_by_row));
                program.extend(steps(&["--sleep", "60ms"]));
            }
            let mut run = Watched::start(&program)?;
            run.until("end-b", DRAWINGS / 2)?;
            let reads = run.so_far();
            run.child.kill()?;
            run.finish()?;
            // A gap is inside a drawing if some of its letters have come,
            // and its end has not.
            let (mut inside, mut between) = (Vec::new(), Vec::new());
            let mut tail = Vec::new();
            for pair in reads.windows(2) {
                tail.extend_from_slice(&pair[0].1);
                let whole = tail.windows(4).rposition(|w| w == b"end-");
                tail.drain(..whole.map_or(0, |at| at + 4));
                let gap = pair[1].0 - pair[0].0;
                if contains(&tail, b"aaaa") || contains(&tail, b"bbbb") {
                    inside.push(gap);
                } else {
                    between.push(gap);
                }
            }
            let how = if row_by_row {
                "a write for each row"
            } else {
                "one write"
            };
            println!("  gaps inside a drawing ({how}): {}", spread(inside));
            between.sort_unstable();
            let usual = between.get(between.len() / 2).copied().unwrap_or_default();
            println!("  gaps between two of them: half under {usual:.2?}");
        }
        let mut program = drawing('a', "end-a", true);
        program.push("last words".to_owned());
        let (mut first, mut text, mut after, mut silent) = (vec![], vec![], vec![], vec![]);
        let mut lost = 0;
        for _ in 0..RUNS {
            let run = Watched::start(&program)?;
            let began = run.began;
            let (reads, gone, closed) = run.finish()?;
            let reads: Reads = reads.into_iter().filter(|(at, _)| *at < closed).collect();
            first.extend(reads.first().map(|(at, _)| *at - began));
            let letters = reads.iter().find(|(_, bytes)| contains(bytes, b"aaaa"));
            text.extend(letters.map(|(at, _)| *at - began));
            // How long nothing had come when more came after the exit.
            let mut since = gone;
            for (at, _) in reads.iter().filter(|(at, _)| *at > gone) {
                silent.push(*at - since);
                since = *at;
            }
            after.push(since - gone);
            let all: Vec<u8> = reads.into_iter().flat_map(|read| read.1).collect();
            lost += usize::from(!contains(&all, b"words"));
        }
        println!("  from the start to the first byte: {}", spread(first));
        println!("  from the start to the program's first: {}", spread(text));
        println!("  from the exit to the last byte: {}", spread(after));
        println!(
            "  silences after the exit that more followed: {}",
            spread(silent)
        );
        println!("  programs whose last words did not come: {lost} of {RUNS}");
        stop.store(true, Ordering::Relaxed);
    }
    Ok(())
}
