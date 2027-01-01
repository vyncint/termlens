//! The program that runs inside a terminal, in xterm and in termlens alike.
//! It knows nothing of either. It writes what it is told to write, and sends
//! back what the terminal answers.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The question whose answer says that all before it have been answered. No
/// terminal has this mode, and each says so with the number in the answer.
pub(crate) const LAST_QUESTION: &[u8] = b"\x1b[?31338$p";
const LAST_ANSWER: &[u8] = b"\x1b[?31338;0$y";

/// How long a terminal may take for one stream before it counts as stuck.
pub(crate) const PATIENCE: Duration = Duration::from_secs(10);

/// Sends `bytes` to the relay at the other end of `to`, and returns what the
/// terminal answered. `stuck` is asked while nothing comes, and says why
/// there is no use in waiting on.
pub(crate) fn exchange(
    to: &mut UnixStream,
    bytes: &[u8],
    mut stuck: impl FnMut() -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    send(to, bytes)?;
    // The relay gives up first, so that its reason is the one reported.
    let until = Instant::now() + PATIENCE * 2;
    to.set_read_timeout(Some(Duration::from_millis(50)))?;
    let answer = loop {
        match receive(to) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => stuck()?,
            answer => break answer?,
        }
    };
    let answer =
        answer.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the terminal ended"))?;
    match answer.split_first() {
        Some((0, answer)) => Ok(answer.to_vec()),
        _ => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "no answer to the last question within {} s; what came is {:?}",
                PATIENCE.as_secs(),
                String::from_utf8_lossy(answer.get(1..).unwrap_or_default())
            ),
        )),
    }
}

fn send(to: &mut UnixStream, bytes: &[u8]) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(bytes)
}

/// The next message, or `None` once the other end is gone. A time limit is
/// for the beginning of a message: the rest of it follows at once.
fn receive(from: &mut UnixStream) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match from.read_exact(&mut length) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let limit = from.read_timeout()?;
    from.set_read_timeout(Some(PATIENCE))?;
    let mut bytes = vec![0; u32::from_le_bytes(length) as usize];
    from.read_exact(&mut bytes)?;
    from.set_read_timeout(limit)?;
    Ok(Some(bytes))
}

/// What the terminal runs: takes one message after another from `socket`.
pub(crate) fn run(socket: &Path) -> io::Result<()> {
    let mut driver = UnixStream::connect(socket)?;
    // Without raw mode the terminal driver would turn a line feed into two
    // characters, echo the answers, and keep them until the end of a line.
    crossterm::terminal::enable_raw_mode()?;
    // Read all the time: a terminal that cannot get rid of its answers stops
    // reading, and then neither side would move.
    let (answers, arrived) = mpsc::channel();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut buffer = [0; 16 * 1024];
        while let Ok(n @ 1..) = input.read(&mut buffer) {
            if answers.send(buffer[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    // Not through the standard library's buffer, which writes a stream in
    // two parts, cut at its last line feed.
    let mut output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    while let Some(bytes) = receive(&mut driver)? {
        output.write_all(&bytes)?;
        let until = Instant::now() + PATIENCE;
        // The first byte says whether the last answer came.
        let mut answer = vec![0];
        while !answer.ends_with(LAST_ANSWER) {
            let left = until.saturating_duration_since(Instant::now());
            let Ok(more) = arrived.recv_timeout(left) else {
                answer[0] = 1;
                break;
            };
            answer.extend_from_slice(&more);
        }
        send(&mut driver, &answer)?;
    }
    Ok(())
}

/// xterm's printer: takes what xterm prints to `socket`.
pub(crate) fn printer(socket: &Path) -> io::Result<()> {
    let mut driver = UnixStream::connect(socket)?;
    let mut input = io::stdin().lock();
    let mut buffer = [0; 16 * 1024];
    while let n @ 1.. = input.read(&mut buffer)? {
        driver.write_all(&buffer[..n])?;
    }
    Ok(())
}
