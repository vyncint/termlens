//! termlens's picture of a stream, from a new terminal for each.

use std::io;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use termlens::{Color, CursorShape, Error, Screen, Style, Terminal};

use crate::ask::{self, Answer, END, FIRST_QUESTION};
use crate::generate::Size;
use crate::picture::{as_drawn, Cell, Colour, History, Look, Picture};
use crate::relay::{self, LAST_QUESTION};
use crate::stream::Stream;

/// Starts the terminals, each with the program from `relay.rs` in it.
pub(crate) struct Lens {
    socket: PathBuf,
    listener: UnixListener,
    itself: PathBuf,
}

/// What termlens makes of a stream.
pub(crate) struct Seen {
    pub(crate) picture: Picture,
    /// The sequences termlens says it does not carry out.
    pub(crate) unsupported: Vec<String>,
}

impl Lens {
    pub(crate) fn new(itself: &Path, dir: &Path, name: &str) -> io::Result<Self> {
        let socket = dir.join(format!("{name}.lens"));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            socket,
            listener,
            itself: itself.to_owned(),
        })
    }

    pub(crate) fn show(&self, stream: &Stream, size: Size) -> io::Result<Seen> {
        let mut terminal = Terminal::builder()
            .size(size.cols, size.rows)
            .arg("--relay")
            .arg(&self.socket)
            .spawn(&self.itself)
            .map_err(io::Error::other)?;
        let mut relay = self.accept()?;
        let bytes = [
            &stream.bytes(),
            END,
            FIRST_QUESTION,
            &ask::common_questions(),
            LAST_QUESTION,
        ]
        .concat();
        // The last answer is written once all before its question is on the
        // screen, so what the screen shows now is the whole stream.
        let answer = relay::exchange(&mut relay, &bytes, || {
            terminal
                .wait_until(|_| true)
                .map(drop)
                .map_err(io::Error::other)
        });
        let answer = match answer {
            Ok(answer) => answer,
            // A panic of the emulator, which a wait reports at once. That is
            // no failure of this comparison, but the worst difference.
            Err(e) => match terminal.wait_until(|_| true) {
                Err(Error::Emulator { detail, .. }) => {
                    return Ok(Seen {
                        picture: Picture::none(size, detail),
                        unsupported: Vec::new(),
                    })
                }
                _ => return Err(e),
            },
        };
        let screen = terminal.screen();
        let answers = ask::answers(&answer)
            .map_err(|says| io::Error::other(format!("termlens's answers do not read: {says}")))?;
        let picture = picture(&screen, &answers).map_err(io::Error::other)?;
        let unsupported = screen.unsupported().iter().map(ToOwned::to_owned).collect();
        Ok(Seen {
            picture,
            unsupported,
        })
    }

    fn accept(&self) -> io::Result<std::os::unix::net::UnixStream> {
        let until = Instant::now() + relay::PATIENCE;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            if Instant::now() > until {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the program inside termlens did not report",
                ));
            }
            thread::sleep(Duration::from_micros(100));
        }
    }
}

fn picture(screen: &Screen, answers: &[Answer]) -> Result<Picture, String> {
    let (cols, rows) = screen.size();
    let mut cells = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    for row in 0..rows {
        for col in 0..cols {
            let cell = screen.cell(row, col).ok_or("a cell outside the screen")?;
            let code = if cell.is_wide_continuation() || cell.contents() == BAD_BYTE {
                0
            } else {
                // As much of the character as xterm can say.
                as_drawn(cell.contents())
                    .chars()
                    .next()
                    .map_or(0x20, |c| u32::from(c) as u16)
            };
            cells.push(Cell {
                code,
                look: look(cell.style()),
            });
        }
    }
    let (row, col, _) = screen.cursor();
    Ok(Picture {
        cols,
        rows,
        cells,
        lines: (0..rows)
            .map(|row| {
                let text = printed(&screen.row_text(row));
                text.trim_end_matches(' ').to_owned()
            })
            .collect(),
        wrapped: (0..rows).map(|row| screen.row_wrapped(row)).collect(),
        history: History::Rows(history(screen)),
        cursor: (row + 1, col + 1),
        reported: ask::position(answers)?,
        modes: ask::modes(answers),
        shape: shape(screen),
        title: screen.title().to_owned(),
        panicked: None,
    })
}

/// What both terminals show for bytes that are no character. In xterm it has
/// no code that can be asked for.
const BAD_BYTE: &str = "\u{fffd}";

/// `text` as xterm prints it, which has a `#` for [`BAD_BYTE`].
fn printed(text: &str) -> String {
    as_drawn(&text.replace(BAD_BYTE, "#"))
}

fn history(screen: &Screen) -> Vec<String> {
    let text = screen.scrollback_text();
    // No row and one blank row are the same text.
    let rows = text.split('\n').map(printed);
    rows.take(screen.scrollback_rows()).collect()
}

fn look(style: &Style) -> Look {
    let colour = |colour: Color| match colour {
        Color::Default => Colour::Default,
        Color::Indexed(i) => Colour::Indexed(i.into()),
        Color::Rgb(r, g, b) => Colour::Rgb(r, g, b),
    };
    let mut out = Look {
        fg: colour(style.fg),
        bg: colour(style.bg),
        ..Look::default()
    };
    out.set("bold", style.bold);
    out.set("dim", style.dim);
    out.set("italic", style.italic);
    out.set("underline", style.underline);
    out.set("blink", style.blink);
    out.set("reverse", style.reverse);
    out.set("conceal", style.conceal);
    out.set("strikethrough", style.strikethrough);
    out
}

/// The shape as `DECSCUSR` numbers it. A program that never named one has
/// xterm's default there, a block that does not blink.
fn shape(screen: &Screen) -> u8 {
    let steady = match screen.cursor_shape() {
        CursorShape::Underline => 4,
        CursorShape::Bar => 6,
        _ => 2,
    };
    steady - u8::from(screen.cursor_blink() == Some(true))
}
