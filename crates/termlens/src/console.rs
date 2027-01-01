//! The console that stands between a program and termlens on Windows: which
//! one it is, and what it says for itself before the program starts (#978).
//!
//! There are two. The one that ships with Windows draws the program's output
//! on a screen of its own and sends its drawing of that, when it gets to it.
//! Microsoft's newer one sends the output as the program wrote it. Somebody
//! who wants the newer one puts it on PATH, and a later Windows may come with
//! it, so termlens goes by neither: the first thing a console says tells
//! which one it is.
//!
//! Both put questions to the terminal and wait for an answer before they let
//! the program start, so what comes first is the console's own:
//!
//! - Windows' own asks where the cursor is, `CSI 6 n`. Once it knows, it
//!   draws its screen for the first time, with the path of the program for a
//!   title.
//! - The newer one asks that as well, and then what the terminal is, `CSI c`.
//!   Windows' own never asks that, and never passes on a program's `CSI c`.
//!
//! On Unix a program writes into the terminal itself, and nothing stands
//! between.

use crate::emu::Query;

/// What stands between the program and termlens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Nothing: what comes is what the program wrote.
    Nothing,
    /// A console that sends its own drawing of what the program wrote, or
    /// one that has not said yet which it is.
    Draws,
    /// A console that sends what the program wrote, as it wrote it.
    PassesOn,
}

/// What of the console's own is still to come at the start of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Its questions.
    Questions,
    /// The title in its first drawing.
    Title,
    Over,
}

/// The console, and how far it has got with what it says first.
#[derive(Debug)]
pub(crate) struct Console {
    kind: Kind,
    stage: Stage,
    /// Output that may be the beginning of something the console says, kept
    /// until enough has come to tell.
    held: Vec<u8>,
}

impl Console {
    /// What stands between a program and termlens on this system, before it
    /// has said anything.
    pub(crate) fn of_this_system() -> Self {
        if cfg!(windows) {
            Self::starting()
        } else {
            Self {
                kind: Kind::Nothing,
                stage: Stage::Over,
                held: Vec::new(),
            }
        }
    }

    /// A console that has not said anything yet.
    pub(crate) fn starting() -> Self {
        Self {
            kind: Kind::Draws,
            stage: Stage::Questions,
            held: Vec::new(),
        }
    }

    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }

    /// Take what the console says for itself off the front of `output`,
    /// which has just come, and return the questions in it. The console waits
    /// for their answers. What is left in `output` is for the screen.
    pub(crate) fn opening(&mut self, output: &mut Vec<u8>) -> Vec<Query> {
        let mut questions = Vec::new();
        if self.stage == Stage::Over {
            return questions;
        }
        self.held.append(output);
        let come = std::mem::take(&mut self.held);
        let mut rest = come.as_slice();
        while self.stage != Stage::Over {
            let (len, for_the_screen) = match (self.stage, front(rest)) {
                (_, Front::Unfinished) => {
                    self.held = rest.to_vec();
                    return questions;
                }
                (Stage::Questions, Front::Sequence(len)) => match &rest[..len] {
                    b"\x1b[6n" => {
                        questions.push(Query::CursorPosition { private: false });
                        (len, false)
                    }
                    b"\x1b[c" => {
                        questions.push(Query::PrimaryDa);
                        self.kind = Kind::PassesOn;
                        self.stage = Stage::Over;
                        (len, false)
                    }
                    // Whether its window, which nobody sees, is shown or
                    // minimized.
                    b"\x1b[1t" | b"\x1b[2t" => (len, false),
                    _ => {
                        self.stage = Stage::Title;
                        (0, true)
                    }
                },
                (Stage::Questions, _) => {
                    self.stage = Stage::Title;
                    (0, true)
                }
                (_, Front::Sequence(len)) => (len, true),
                (_, Front::Title(len)) => {
                    self.stage = Stage::Over;
                    (len, !names_a_program(&rest[..len]))
                }
                (_, Front::Other) => {
                    self.stage = Stage::Over;
                    (0, true)
                }
            };
            let (front, behind) = rest.split_at(len);
            if for_the_screen {
                output.extend_from_slice(front);
            }
            rest = behind;
        }
        output.extend_from_slice(rest);
        questions
    }
}

/// Whether `title`, a whole `OSC 0`, gives the path of a program, which is
/// the title Windows gives a console that has just been opened. It puts a
/// word before it for an administrator.
fn names_a_program(title: &[u8]) -> bool {
    let title = String::from_utf8_lossy(title).to_ascii_lowercase();
    let path = title.trim_end_matches('\x07');
    path.contains('\\')
        && [".exe", ".com", ".bat", ".cmd"]
            .iter()
            .any(|kind| path.ends_with(kind))
}

/// What output begins with.
#[derive(Debug, PartialEq, Eq)]
enum Front {
    /// A control sequence, `CSI …`, of so many bytes.
    Sequence(usize),
    /// A title, `OSC 0 ; … BEL`, of so many bytes.
    Title(usize),
    /// The beginning of one of the two, or nothing yet.
    Unfinished,
    Other,
}

/// More than a console's title takes, which is a path. Something longer that
/// has not ended is no title, and is not kept from the screen.
const LONGEST: usize = 2048;

fn front(output: &[u8]) -> Front {
    let unfinished = if output.len() > LONGEST {
        Front::Other
    } else {
        Front::Unfinished
    };
    match output {
        [] | [0x1b] | [0x1b, b']'] | [0x1b, b']', b'0'] => unfinished,
        [0x1b, b'[', rest @ ..] => {
            let inside = rest.iter().take_while(|b| matches!(b, 0x20..=0x3f));
            let inside = inside.count();
            match rest.get(inside) {
                Some(0x40..=0x7e) => Front::Sequence(inside + 3),
                Some(_) => Front::Other,
                None => unfinished,
            }
        }
        [0x1b, b']', b'0', b';', text @ ..] => match text.iter().position(|b| *b < 0x20) {
            Some(end) if text[end] == 0x07 => Front::Title(end + 5),
            Some(_) => Front::Other,
            None => unfinished,
        },
        _ => Front::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What comes of `pieces`, each a read of its own: what the screen gets,
    /// and the questions.
    fn read(console: &mut Console, pieces: &[&[u8]]) -> (String, Vec<Query>) {
        let (mut screen, mut questions) = (Vec::new(), Vec::new());
        for piece in pieces {
            let mut output = piece.to_vec();
            questions.extend(console.opening(&mut output));
            screen.extend(output);
        }
        (String::from_utf8(screen).unwrap(), questions)
    }

    /// Read `stream` whole, in two pieces cut at every place, and a byte at
    /// a time, and require the same of each: this on the screen, these
    /// questions, this kind of console.
    #[track_caller]
    fn always(stream: &[u8], screen: &str, questions: &[Query], kind: Kind) {
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        let cut = (0..stream.len()).map(|at| vec![&stream[..at], &stream[at..]]);
        for pieces in cut.chain([bytes]) {
            let mut console = Console::starting();
            let got = read(&mut console, &pieces);
            assert_eq!(got, (screen.to_owned(), questions.to_vec()), "{pieces:?}");
            assert_eq!(console.kind(), kind, "{pieces:?}");
        }
    }

    const WHERE: Query = Query::CursorPosition { private: false };
    const WHAT: Query = Query::PrimaryDa;

    /// As it came on Windows Server 2022 and 2025 from the console of
    /// 1.25.261218001, `hello` being the program's.
    #[test]
    fn the_newer_console_asks_what_the_terminal_is() {
        always(
            b"\x1b[1t\x1b[6n\x1b[c\x1b[?1004h\x1b[?9001h\x1b[1;1Hhello",
            "\x1b[?1004h\x1b[?9001h\x1b[1;1Hhello",
            &[WHERE, WHAT],
            Kind::PassesOn,
        );
    }

    /// As it came from the console that ships with Windows Server 2025, and
    /// with 2022.
    #[test]
    fn windows_own_console_gives_itself_a_title() {
        always(
            b"\x1b[6n\x1b[?9001h\x1b[?1004h\x1b[m\x1b]0;C:\\Windows\\system32\\cmd.exe\x07\x1b[?25hhello",
            "\x1b[?9001h\x1b[?1004h\x1b[m\x1b[?25hhello",
            &[WHERE],
            Kind::Draws,
        );
        always(
            b"\x1b[6n\x1b[m\x1b]0;Administrator:  D:\\a\\APP.EXE\x07\x1b[?25hhello",
            "\x1b[m\x1b[?25hhello",
            &[WHERE],
            Kind::Draws,
        );
    }

    /// Only the first title, and only the path of a program: a program may
    /// have set its own before the console drew for the first time.
    #[test]
    fn the_title_of_the_program_stays() {
        for own in [
            "\x1b[m\x1b]0;my app\x07hello",
            "\x1b[m\x1b]0;C:\\notes\\draft.txt\x07hello",
            "\x1b[mhello\x1b]0;C:\\Windows\\system32\\cmd.exe\x07",
        ] {
            let stream = format!("\x1b[6n{own}");
            always(stream.as_bytes(), own, &[WHERE], Kind::Draws);
        }
        let path = "\x1b]0;C:\\app.exe\x07";
        let stream = format!("\x1b[6n{path}{path}");
        always(stream.as_bytes(), path, &[WHERE], Kind::Draws);
    }

    /// The program's questions are its own, and come to the screen with
    /// where the cursor was when it asked.
    #[test]
    fn what_a_program_asks_is_left_alone() {
        always(
            b"\x1b[6n\x1b[c\x1b[6n\x1b[c\x1b[1t",
            "\x1b[6n\x1b[c\x1b[1t",
            &[WHERE, WHAT],
            Kind::PassesOn,
        );
        always(b"hello\x1b[6n", "hello\x1b[6n", &[], Kind::Draws);
    }

    #[test]
    fn a_title_that_does_not_end_is_not_kept_from_the_screen() {
        let endless = format!("\x1b]0;{}", "C:\\".repeat(LONGEST));
        let mut console = Console::starting();
        let pieces: Vec<&[u8]> = endless.as_bytes().chunks(100).collect();
        assert_eq!(read(&mut console, &pieces), (endless.clone(), vec![]));
        assert_eq!(read(&mut console, &[b"hello"]), ("hello".into(), vec![]));
    }

    #[test]
    fn with_nothing_between_all_of_it_is_the_program_s() {
        let mut console = Console {
            kind: Kind::Nothing,
            stage: Stage::Over,
            held: Vec::new(),
        };
        let stream = b"\x1b[6n\x1b[c\x1b]0;C:\\app.exe\x07hello";
        let same = String::from_utf8(stream.to_vec()).unwrap();
        assert_eq!(read(&mut console, &[stream]), (same, vec![]));
        assert_eq!(console.kind(), Kind::Nothing);
    }

    #[cfg(not(windows))]
    #[test]
    fn nothing_stands_between_on_unix() {
        assert_eq!(Console::of_this_system().kind(), Kind::Nothing);
    }
}
