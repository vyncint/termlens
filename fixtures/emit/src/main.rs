//! termlens fixture: writes exactly the bytes its arguments describe, in
//! order, then waits, sleeps, reads or exits as told — the program under
//! test wherever the suite used to run `sh -c 'printf …; read _'` (#249).
//!
//! A shell was a variable in every test that was not about the shell: which
//! `sh` runs decides how `printf` reads `\033`, what `read` does at EOF, how
//! fast a loop spins — and whether there is a shell at all. This is the same
//! program on every platform, with an argument per step and no quoting to
//! decode. Steps apply left to right:
//!
//! ```text
#![doc = include_str!("steps.txt")]
//! ```
//!
//! Every emitting step is one `write_all` and a flush, so a test that wants
//! two writes says so with two steps. `--wait` at EOF exits 0: a harness that
//! closed the terminal has finished with it.
//!
//! Fixture rules: **no timing but the explicit `--sleep` and `--sip`, the 2s
//! of `--read-quiet`, and the 10 ms poll `--idle` waits for SIGTERM with; std,
//! plus `libc` on Unix for the terminal-mode, ioctl and signal steps, the
//! console's own calls on Windows for the first two, and nothing else.** A
//! dependency with behaviour of its own would make this a second thing the
//! suite tests; a clock would make it a second source of flakiness. Windows
//! has no signals, and elsewhere there is no terminal to ask: the steps that
//! need one are accepted there and do nothing, so that a program reads the
//! same everywhere.

use std::io::{self, BufRead, Write};
use std::process;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The step language, and the only copy of it: the module header above
/// includes this same file, so `emit --help` and the doc a test author
/// reads cannot say different things (#304). `check-emit-steps.sh` holds
/// it against the match arms below.
const STEPS: &str = include_str!("steps.txt");

/// What `-h`/`--help` prints. Only the banner is written here; every step
/// comes from [`STEPS`].
fn help() -> String {
    format!(
        "usage: emit [STEP]...\n\n\
         A termlens fixture: writes exactly the bytes its steps describe, in\n\
         order, then waits, sleeps, reads or exits as told. Steps apply left\n\
         to right.\n\n{STEPS}"
    )
}

#[derive(Debug, Clone)]
enum Step {
    Write(Vec<u8>),
    Sleep(Duration),
    Wait,
    WaitFor(String),
    Panic(String),
    EchoLine,
    Echo,
    Seq(u64),
    Cwd,
    Pid,
    Now,
    Env(String),
    Environ,
    Create(String),
    Exit(i32),
    RawMode,
    NoIcrnl,
    Read(usize),
    Skip(usize),
    Sip(Duration),
    ReadHex(usize),
    ReadQuiet(usize),
    ReadCount(usize, u8),
    Winsize,
    Resized(String),
    KillSelf,
    OnTerm(Vec<u8>, i32),
    Idle,
}

fn usage(reason: &str) -> ! {
    eprintln!("emit: {reason}");
    eprintln!("emit --help lists every step");
    process::exit(2)
}

/// Decode `--raw`: `\e` `\n` `\r` `\t` `\a` `\\` and `\xNN`; every other
/// byte is itself. `\{N SPEC}` is SPEC decoded, N times over: Windows takes a
/// command line of 32,767 characters at most. A lone or malformed escape is
/// an error, not a guess.
fn raw(spec: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(spec.len());
    let mut chars = spec.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('e') => out.push(0x1b),
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('a') => out.push(0x07),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(b) if hex.len() == 2 => out.push(b),
                    _ => usage(&format!("--raw: `\\x{hex}` is not two hex digits")),
                }
            }
            Some('{') => {
                let spec = chars.as_str();
                let repeated = spec.split_once('}').and_then(|(inside, rest)| {
                    let (times, spec) = inside.split_once(' ')?;
                    Some((times.parse().ok()?, spec, rest))
                });
                let Some((times, repeated, rest)) = repeated else {
                    usage(&format!(
                        "--raw: `\\{{{spec}` does not begin with `\\{{N SPEC}}`"
                    ))
                };
                out.extend(raw(repeated).repeat(times));
                chars = rest.chars();
            }
            other => usage(&format!(
                "--raw: unknown escape `\\{}`",
                other.map_or(String::new(), String::from)
            )),
        }
    }
    out
}

/// `250ms`, `1.5s`, `2s`.
fn duration(spec: &str) -> Duration {
    let (number, unit) = spec.strip_suffix("ms").map_or_else(
        || (spec.strip_suffix('s').unwrap_or(spec), 1.0),
        |n| (n, 0.001),
    );
    match number.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Duration::from_secs_f64(v * unit),
        _ => usage(&format!(
            "--sleep: `{spec}` is not a duration like 250ms or 1.5s"
        )),
    }
}

fn count(flag: &str, value: &str) -> usize {
    value
        .parse()
        .unwrap_or_else(|_| usage(&format!("{flag} needs a byte count")))
}

/// The steps, and the index the forever-loop starts at, if there is one.
fn parse(args: impl Iterator<Item = String>) -> (Vec<Step>, Option<usize>) {
    let mut steps = Vec::new();
    let mut loop_from = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut next = |flag: &str| {
            args.next()
                .unwrap_or_else(|| usage(&format!("{flag} needs a value")))
        };
        let step = match arg.as_str() {
            // Before anything is parsed, so `emit --help` explains itself
            // whatever follows it. Not a Step: it never reaches `run`.
            "-h" | "--help" => {
                print!("{}", help());
                let _ = io::stdout().flush();
                process::exit(0);
            }
            "NL" => Step::Write(b"\n".to_vec()),
            "CR" => Step::Write(b"\r".to_vec()),
            "--text" => Step::Write(next("--text").into_bytes()),
            "--esc" => {
                let mut b = vec![0x1b];
                b.extend_from_slice(next("--esc").as_bytes());
                Step::Write(b)
            }
            "--csi" => {
                let mut b = b"\x1b[".to_vec();
                b.extend_from_slice(next("--csi").as_bytes());
                Step::Write(b)
            }
            "--raw" => Step::Write(raw(&next("--raw"))),
            "--sleep" => Step::Sleep(duration(&next("--sleep"))),
            "--wait" => Step::Wait,
            "--wait-for" => Step::WaitFor(next("--wait-for")),
            "--echo-line" => Step::EchoLine,
            "--echo" => Step::Echo,
            "--seq" => Step::Seq(
                next("--seq")
                    .parse()
                    .unwrap_or_else(|_| usage("--seq needs a count")),
            ),
            "--cwd" => Step::Cwd,
            "--pid" => Step::Pid,
            "--now" => Step::Now,
            "--env" => Step::Env(next("--env")),
            "--environ" => Step::Environ,
            "--create" => Step::Create(next("--create")),
            "--exit" => Step::Exit(
                next("--exit")
                    .parse()
                    .unwrap_or_else(|_| usage("--exit needs an exit code")),
            ),
            "--panic" => Step::Panic(next("--panic")),
            "--loop" => {
                loop_from = Some(steps.len());
                continue;
            }
            "--raw-mode" => Step::RawMode,
            "--no-icrnl" => Step::NoIcrnl,
            "--read" => Step::Read(count("--read", &next("--read"))),
            "--skip" => Step::Skip(count("--skip", &next("--skip"))),
            "--sip" => Step::Sip(duration(&next("--sip"))),
            "--read-hex" => Step::ReadHex(count("--read-hex", &next("--read-hex"))),
            "--read-quiet" => Step::ReadQuiet(count("--read-quiet", &next("--read-quiet"))),
            "--read-count" => {
                let n = count("--read-count", &next("--read-count"));
                let which = next("--read-count");
                match which.as_bytes() {
                    [b] => Step::ReadCount(n, *b),
                    _ => usage("--read-count needs one byte to count"),
                }
            }
            "--winsize" => Step::Winsize,
            "--resized" => Step::Resized(tty::winsize().unwrap_or_default()),
            "--kill-self" => Step::KillSelf,
            "--on-term" => {
                let text = next("--on-term").into_bytes();
                let code = next("--on-term")
                    .parse()
                    .unwrap_or_else(|_| usage("--on-term needs an exit code"));
                Step::OnTerm(text, code)
            }
            "--idle" => Step::Idle,
            other if other.starts_with("--") => usage(&format!("unknown step `{other}`")),
            text => Step::Write(text.as_bytes().to_vec()),
        };
        steps.push(step);
    }
    (steps, loop_from)
}

/// Read one line from stdin. `None` at EOF — the terminal is gone.
fn line(stdin: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut s = String::new();
    if stdin.read_line(&mut s)? == 0 {
        return Ok(None);
    }
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    Ok(Some(s))
}

/// A reply as a grid can show it: ESC as `E`, BEL as `G`, the rest itself.
fn legible(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .map(|&b| match b {
            0x1b => b'E',
            0x07 => b'G',
            other => other,
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_exact(stdin: &mut impl BufRead, n: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    stdin.read_exact(&mut buf)?;
    Ok(buf)
}

/// What the `--on-term` handler is to do, once a SIGTERM has arrived.
struct OnTerm {
    text: Vec<u8>,
    code: i32,
}

fn run(
    steps: &[Step],
    out: &mut impl Write,
    stdin: &mut impl BufRead,
    on_term: &mut Option<OnTerm>,
) -> io::Result<()> {
    for step in steps {
        match step {
            Step::Write(bytes) => out.write_all(bytes)?,
            Step::Sleep(d) => std::thread::sleep(*d),
            Step::Wait => {
                if line(stdin)?.is_none() {
                    process::exit(0);
                }
            }
            // Every step before this one ended in a flush, so what was
            // drawn is already on the terminal; the panic message follows
            // it on stderr, which in a PTY is the same screen (#311).
            Step::Panic(message) => panic!("{message}"),
            Step::WaitFor(word) => loop {
                match line(stdin)? {
                    Some(l) if l == *word => break,
                    Some(_) => {}
                    None => process::exit(0),
                }
            },
            Step::EchoLine => match line(stdin)? {
                Some(l) => out.write_all(l.as_bytes())?,
                None => process::exit(0),
            },
            Step::Echo => {
                let mut buf = String::new();
                while stdin.read_line(&mut buf)? > 0 {
                    out.write_all(buf.as_bytes())?;
                    out.flush()?;
                    buf.clear();
                }
            }
            Step::Seq(n) => {
                for i in 1..=*n {
                    writeln!(out, "{i}")?;
                }
            }
            Step::Cwd => {
                let dir = std::env::current_dir()?;
                out.write_all(dir.to_string_lossy().as_bytes())?;
            }
            Step::Pid => write!(out, "{}", process::id())?,
            Step::Now => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                write!(out, "{}", now.unwrap_or_default().as_micros())?;
            }
            Step::Env(name) => match std::env::var_os(name) {
                Some(value) => out.write_all(value.to_string_lossy().as_bytes())?,
                None => out.write_all(b"unset")?,
            },
            Step::Environ => {
                let mut vars: Vec<String> = std::env::vars_os()
                    .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
                    .collect();
                vars.sort();
                for var in vars {
                    writeln!(out, "{var}")?;
                }
            }
            Step::Create(path) => {
                std::fs::File::create(path)?;
            }
            Step::Exit(code) => {
                out.flush()?;
                process::exit(*code);
            }
            Step::RawMode => tty::raw_mode(false)?,
            Step::NoIcrnl => tty::raw_mode(true)?,
            Step::Read(n) => out.write_all(&legible(&read_exact(stdin, *n)?))?,
            Step::Skip(n) => {
                read_exact(stdin, *n)?;
            }
            Step::Sip(pause) => tty::sip(stdin, *pause)?,
            Step::ReadHex(n) => out.write_all(hex(&read_exact(stdin, *n)?).as_bytes())?,
            Step::ReadQuiet(n) => out.write_all(&legible(&tty::read_quiet(stdin, *n)?))?,
            Step::ReadCount(n, which) => {
                let got = read_exact(stdin, *n)?;
                write!(out, "{}", got.iter().filter(|b| *b == which).count())?;
            }
            Step::Winsize => out.write_all(tty::winsize()?.as_bytes())?,
            Step::Resized(at_start) => {
                while tty::winsize()? == *at_start {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            Step::KillSelf => {
                out.flush()?;
                tty::kill_self();
            }
            Step::OnTerm(text, code) => {
                tty::trap_term();
                *on_term = Some(OnTerm {
                    text: text.clone(),
                    code: *code,
                });
            }
            Step::Idle => loop {
                if tty::term_received() {
                    if let Some(OnTerm { text, code }) = on_term.take() {
                        out.write_all(&text)?;
                        out.flush()?;
                        process::exit(code);
                    }
                    process::exit(0);
                }
                std::thread::sleep(Duration::from_millis(10));
            },
        }
        out.flush()?;
    }
    Ok(())
}

fn main() {
    let (steps, loop_from) = parse(std::env::args().skip(1));
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let stdin = io::stdin();
    let mut stdin = tty::typed(stdin.lock());
    let mut on_term = None;
    // A write that fails is the terminal going away under us — the harness
    // has torn down. Nothing to report to, so nothing to report.
    let result = match loop_from {
        Some(from) => run(&steps[..from], &mut out, &mut stdin, &mut on_term).and_then(|()| loop {
            run(&steps[from..], &mut out, &mut stdin, &mut on_term)?;
        }),
        None => run(&steps, &mut out, &mut stdin, &mut on_term),
    };
    if result.is_err() {
        process::exit(0);
    }
}

/// The terminal-mode, ioctl and signal steps: one `tcsetattr`, one `ioctl`,
/// one `raise`, one `signal`. Everything the shell scripts reached for
/// `stty`, `python3 -c 'fcntl.ioctl…'`, `kill -TERM $$` and `trap` to do.
#[cfg(unix)]
mod tty {
    use std::fs::File;
    use std::io::{self, BufRead, Read};
    use std::os::fd::AsFd;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    static TERM_RECEIVED: AtomicBool = AtomicBool::new(false);

    /// What the terminal types, as the steps read it: the line discipline
    /// has turned a CR into a newline already, where it is to.
    pub(super) fn typed(stdin: impl BufRead) -> impl BufRead {
        stdin
    }

    fn termios() -> io::Result<libc::termios> {
        // SAFETY: a zeroed termios is a valid value for tcgetattr to fill.
        #[allow(unsafe_code)]
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0 and a live, writable termios.
        #[allow(unsafe_code)]
        if unsafe { libc::tcgetattr(0, &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(t)
    }

    fn apply(t: &libc::termios) -> io::Result<()> {
        // SAFETY: fd 0 and a termios tcgetattr filled.
        #[allow(unsafe_code)]
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// `stty -icanon -echo`, and `-icrnl` when asked.
    pub(super) fn raw_mode(no_icrnl: bool) -> io::Result<()> {
        let mut t = termios()?;
        t.c_lflag &= !(libc::ICANON | libc::ECHO);
        if no_icrnl {
            t.c_iflag &= !libc::ICRNL;
        }
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
        apply(&t)
    }

    /// Up to `max` bytes, ending after two seconds without one — `stty min
    /// 0 time 20` for the duration of the read, then back to blocking.
    pub(super) fn read_quiet(stdin: &mut impl BufRead, max: usize) -> io::Result<Vec<u8>> {
        let mut t = termios()?;
        let before = t;
        t.c_cc[libc::VMIN] = 0;
        t.c_cc[libc::VTIME] = 20;
        apply(&t)?;
        let mut out = Vec::new();
        let mut buf = [0u8; 256];
        while out.len() < max {
            let want = buf.len().min(max - out.len());
            match stdin.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    apply(&before)?;
                    return Err(e);
                }
            }
        }
        apply(&before)?;
        Ok(out)
    }

    /// One byte per read until EOF, a read every `pause`, straight from the
    /// descriptor: `stdin` is buffered and reads up to 8 KiB ahead.
    ///
    /// Each read is due `pause` after the last one was due, not after it was
    /// done: on a busy machine a sleep ends late, and the rate would fall
    /// with it. Time spent waiting for input is not made up for.
    pub(super) fn sip(_stdin: &mut impl BufRead, pause: Duration) -> io::Result<()> {
        let mut bytes = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let mut due = Instant::now();
        loop {
            let asked = Instant::now();
            if bytes.read(&mut [0u8; 1])? == 0 {
                return Ok(());
            }
            let now = Instant::now();
            if now - asked > pause {
                due = now;
            }
            due += pause;
            std::thread::sleep(due.saturating_duration_since(now));
        }
    }

    /// `TIOCGWINSZ`, as `COLSxROWS px WIDTHxHEIGHT`.
    pub(super) fn winsize() -> io::Result<String> {
        // SAFETY: a zeroed winsize is a valid value for the ioctl to fill.
        #[allow(unsafe_code)]
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0, the request the struct is for, and a live struct.
        #[allow(unsafe_code)]
        if unsafe { libc::ioctl(0, libc::TIOCGWINSZ, &mut ws) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(format!(
            "{}x{} px {}x{}",
            ws.ws_col, ws.ws_row, ws.ws_xpixel, ws.ws_ypixel
        ))
    }

    pub(super) fn kill_self() -> ! {
        // SAFETY: raise(3) touches no memory.
        #[allow(unsafe_code)]
        unsafe {
            libc::raise(libc::SIGTERM);
        }
        // With the default disposition the line above did not return.
        std::process::exit(0)
    }

    extern "C" fn on_term(_: libc::c_int) {
        TERM_RECEIVED.store(true, Ordering::SeqCst);
    }

    pub(super) fn trap_term() {
        // SAFETY: the handler only stores to an atomic, which is
        // async-signal-safe; the function pointer outlives the process.
        #[allow(unsafe_code)]
        unsafe {
            libc::signal(libc::SIGTERM, on_term as *const () as libc::sighandler_t);
        }
    }

    pub(super) fn term_received() -> bool {
        TERM_RECEIVED.load(Ordering::SeqCst)
    }
}

/// The same steps by the console's own calls: `SetConsoleMode` for
/// `tcsetattr`, `GetConsoleScreenBufferInfo` for the ioctl. There are no
/// signals on Windows, so `--kill-self` exits with the code a shell gives a
/// program that SIGTERM ended, and no SIGTERM is ever received.
#[cfg(windows)]
mod tty {
    use std::io::{self, BufRead, Read};
    use std::os::windows::io::{AsRawHandle, RawHandle};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    const KEY_EVENT: u16 = 0x0001;

    /// `INPUT_RECORD`, with the `KEY_EVENT_RECORD` in it, the largest event
    /// there is.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct InputRecord {
        kind: u16,
        _padding: u16,
        key_down: i32,
        _repeat: u16,
        _key: u16,
        _scan: u16,
        character: u16,
        _control: u32,
    }

    /// `CONSOLE_SCREEN_BUFFER_INFO`, of which only `window` is read.
    #[repr(C)]
    #[derive(Default)]
    struct ScreenBufferInfo {
        _size: [i16; 2],
        _cursor: [i16; 2],
        _attributes: u16,
        /// Left, top, right, bottom, all inclusive.
        window: [i16; 4],
        _max_window: [i16; 2],
    }

    #[allow(unsafe_code)]
    extern "system" {
        fn GetConsoleMode(console: RawHandle, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: RawHandle, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(console: RawHandle, info: *mut ScreenBufferInfo) -> i32;
        fn PeekConsoleInputW(
            console: RawHandle,
            records: *mut InputRecord,
            room: u32,
            found: *mut u32,
        ) -> i32;
    }

    /// Whether a CR is to be read as a newline, as ICRNL has it on Unix. In
    /// the console's line mode, which starts out on, the console does that.
    static CR_IS_NEWLINE: AtomicBool = AtomicBool::new(false);

    /// How many bytes have been read from the console and not yet by a step.
    static READ_AHEAD: AtomicUsize = AtomicUsize::new(0);

    fn check(done: i32) -> io::Result<()> {
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Line input and echo off, and keys as the escape sequences a terminal
    /// types, which a console otherwise turns into events of its own.
    pub(super) fn raw_mode(no_icrnl: bool) -> io::Result<()> {
        let console = io::stdin().as_raw_handle();
        let mut mode = 0;
        // SAFETY: a live handle, and a u32 for the call to fill.
        #[allow(unsafe_code)]
        check(unsafe { GetConsoleMode(console, &mut mode) })?;
        mode &= !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT);
        mode |= ENABLE_VIRTUAL_TERMINAL_INPUT;
        // SAFETY: a live handle, and a number.
        #[allow(unsafe_code)]
        check(unsafe { SetConsoleMode(console, mode) })?;
        CR_IS_NEWLINE.store(!no_icrnl, Ordering::SeqCst);
        Ok(())
    }

    pub(super) fn sip(stdin: &mut impl BufRead, pause: Duration) -> io::Result<()> {
        while stdin.read(&mut [0u8; 1])? > 0 {
            std::thread::sleep(pause);
        }
        Ok(())
    }

    /// Up to `max` bytes, ending after two seconds without one.
    pub(super) fn read_quiet(stdin: &mut impl BufRead, max: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        while out.len() < max {
            if READ_AHEAD.load(Ordering::SeqCst) == 0 && !typed_within(Duration::from_secs(2))? {
                break;
            }
            let there = stdin.fill_buf()?;
            if there.is_empty() {
                break;
            }
            let n = there.len().min(max - out.len());
            out.extend_from_slice(&there[..n]);
            stdin.consume(n);
        }
        Ok(out)
    }

    /// Whether there is a character to read by the time `limit` is over. A
    /// read would wait for one: the console also lists keys let go, and
    /// changes of its size and its focus, and a read passes over those.
    fn typed_within(limit: Duration) -> io::Result<bool> {
        let console = io::stdin().as_raw_handle();
        let asked = Instant::now();
        let mut records = [InputRecord::default(); 256];
        loop {
            let mut found = 0;
            // SAFETY: a live handle, room for as many records as the call is
            // told, laid out as it fills them, and a u32 for their number.
            #[allow(unsafe_code)]
            check(unsafe { PeekConsoleInputW(console, records.as_mut_ptr(), 256, &mut found) })?;
            let typed = records
                .iter()
                .take(found as usize)
                .any(|r| r.kind == KEY_EVENT && r.key_down != 0 && r.character != 0);
            if typed || asked.elapsed() >= limit {
                return Ok(typed);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The console window's size, as `COLSxROWS px 0x0`: a console has no
    /// size in pixels.
    pub(super) fn winsize() -> io::Result<String> {
        let mut info = ScreenBufferInfo::default();
        let console = io::stdout().as_raw_handle();
        // SAFETY: a live handle, and a struct laid out as the call fills it.
        #[allow(unsafe_code)]
        check(unsafe { GetConsoleScreenBufferInfo(console, &mut info) })?;
        let [left, top, right, bottom] = info.window;
        Ok(format!("{}x{} px 0x0", right - left + 1, bottom - top + 1))
    }

    pub(super) fn kill_self() -> ! {
        std::process::exit(143)
    }

    pub(super) fn trap_term() {}

    pub(super) fn term_received() -> bool {
        false
    }

    /// What the terminal types, as the steps read it: with a CR turned into
    /// a newline once raw mode is on and ICRNL is not off, which a console
    /// has no mode for.
    pub(super) fn typed(stdin: impl BufRead) -> impl BufRead {
        Typed {
            stdin,
            ahead: Vec::new(),
            taken: 0,
        }
    }

    struct Typed<R> {
        stdin: R,
        ahead: Vec<u8>,
        /// How much of `ahead` a step has read.
        taken: usize,
    }

    impl<R: BufRead> Read for Typed<R> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.fill_buf()?.read(out)?;
            self.consume(n);
            Ok(n)
        }
    }

    impl<R: BufRead> BufRead for Typed<R> {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if self.taken == self.ahead.len() {
                self.ahead = self.stdin.fill_buf()?.to_vec();
                self.stdin.consume(self.ahead.len());
                self.taken = 0;
                if CR_IS_NEWLINE.load(Ordering::SeqCst) {
                    for byte in self.ahead.iter_mut().filter(|byte| **byte == b'\r') {
                        *byte = b'\n';
                    }
                }
                READ_AHEAD.store(self.ahead.len(), Ordering::SeqCst);
            }
            Ok(&self.ahead[self.taken..])
        }

        fn consume(&mut self, n: usize) {
            self.taken += n;
            READ_AHEAD.store(self.ahead.len() - self.taken, Ordering::SeqCst);
        }
    }
}

/// Elsewhere there is no line discipline to switch off and no signal to
/// trap; the steps are accepted so a program reads the same everywhere.
#[cfg(not(any(unix, windows)))]
mod tty {
    use std::io::{self, BufRead};
    use std::time::Duration;

    pub(super) fn typed(stdin: impl BufRead) -> impl BufRead {
        stdin
    }

    pub(super) fn raw_mode(_no_icrnl: bool) -> io::Result<()> {
        Ok(())
    }

    pub(super) fn sip(stdin: &mut impl BufRead, pause: Duration) -> io::Result<()> {
        while stdin.read(&mut [0u8; 1])? > 0 {
            std::thread::sleep(pause);
        }
        Ok(())
    }

    pub(super) fn read_quiet(stdin: &mut impl BufRead, max: usize) -> io::Result<Vec<u8>> {
        let mut out = vec![0u8; max];
        let n = stdin.read(&mut out)?;
        out.truncate(n);
        Ok(out)
    }

    pub(super) fn winsize() -> io::Result<String> {
        Ok("unsupported".to_owned())
    }

    pub(super) fn kill_self() -> ! {
        std::process::exit(143)
    }

    pub(super) fn trap_term() {}

    pub(super) fn term_received() -> bool {
        false
    }
}
