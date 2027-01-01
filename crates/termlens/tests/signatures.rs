//! The types of every public function, field and variant.
//!
//! `cargo semver-checks` compares each pull request with the last release, and
//! does not see a type that has changed under the same name. That breaks
//! whoever uses it, all the same. Here it does not compile.
//!
//! If you have to change a line that is here already, it is a breaking change:
//! CONTRIBUTING.md, section 7, says what that needs. Something new gets a new
//! line, and the test at the end says so if a function has none.

// Long types are what this is about.
#![allow(clippy::type_complexity)]

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

#[cfg(feature = "decode")]
use termlens::{Bitmap, DecodeError};
use termlens::{
    Cell, Chord, Clipboard, Color, CursorShape, Error, ExitStatus, FrameTiming, Graphics,
    GraphicsAction, GraphicsFormat, GraphicsPayload, GraphicsProtocol, GraphicsSeen,
    GraphicsTransmission, Key, Link, Location, MouseButton, MouseChord, MouseMode, MouseModes,
    Recorder, Recording, Result, Run, Screen, ScreenDiff, ScreenWithStyles, Scroll, ScrollChord,
    Style, Terminal, TerminalBuilder, Unsupported,
};

/// A condition on a screen, and one on a cell. Rust 1.85 takes what only a
/// `const _` uses for unused.
#[allow(dead_code)]
type Ask = fn(&Screen) -> bool;
#[allow(dead_code)]
type AskCell = fn(&Cell) -> bool;

/// `Type::function: fn(arguments) -> result;`, as often as a call can be given
/// something else.
macro_rules! signatures {
    ($($function:path: $type:ty;)+) => {
        $(const _: $type = $function;)+
    };
}

signatures! {
    Cell::contents: fn(&Cell) -> &str;
    Cell::is_wide: fn(&Cell) -> bool;
    Cell::is_wide_continuation: fn(&Cell) -> bool;
    Cell::style: fn(&Cell) -> &Style;

    Chord::alt: fn(Chord) -> Chord;
    Chord::ctrl: fn(Chord) -> Chord;
    Chord::encode: fn(&Chord) -> Vec<u8>;
    Chord::shift: fn(Chord) -> Chord;

    Clipboard::targets: fn(&Clipboard) -> &str;
    Clipboard::text: fn(&Clipboard) -> Option<&str>;

    Error::screen: fn(&Error) -> Option<&Screen>;

    ExitStatus::code: fn(&ExitStatus) -> Option<u32>;
    ExitStatus::signal: fn(&ExitStatus) -> Option<&str>;
    ExitStatus::success: fn(&ExitStatus) -> bool;

    FrameTiming::duration: fn(&FrameTiming) -> Duration;
    FrameTiming::index: fn(&FrameTiming) -> u64;
    FrameTiming::printable_chars: fn(&FrameTiming) -> u32;

    GraphicsAction::carries_image: fn(GraphicsAction) -> bool;

    GraphicsPayload::action: fn(&GraphicsPayload) -> GraphicsAction;
    GraphicsPayload::at: fn(&GraphicsPayload) -> (u16, u16);
    GraphicsPayload::bytes: fn(&GraphicsPayload) -> u64;
    GraphicsPayload::cells: fn(&GraphicsPayload) -> Option<(u16, u16)>;
    GraphicsPayload::chunks: fn(&GraphicsPayload) -> u32;
    GraphicsPayload::compressed: fn(&GraphicsPayload) -> bool;
    GraphicsPayload::data: fn(&GraphicsPayload) -> Option<&[u8]>;
    GraphicsPayload::format: fn(&GraphicsPayload) -> GraphicsFormat;
    GraphicsPayload::id: fn(&GraphicsPayload) -> Option<u32>;
    GraphicsPayload::protocol: fn(&GraphicsPayload) -> GraphicsProtocol;
    GraphicsPayload::size: fn(&GraphicsPayload) -> Option<(u32, u32)>;
    GraphicsPayload::transmission: fn(&GraphicsPayload) -> Option<GraphicsTransmission>;

    GraphicsSeen::bytes: fn(&GraphicsSeen) -> u64;
    GraphicsSeen::deletes: fn(&GraphicsSeen) -> u32;
    GraphicsSeen::is_empty: fn(&GraphicsSeen) -> bool;
    GraphicsSeen::kitty: fn(&GraphicsSeen) -> u32;
    GraphicsSeen::last: fn(&GraphicsSeen) -> Option<&GraphicsPayload>;
    GraphicsSeen::payloads: fn(&GraphicsSeen) -> &[GraphicsPayload];
    GraphicsSeen::sixel: fn(&GraphicsSeen) -> u32;
    GraphicsSeen::total: fn(&GraphicsSeen) -> u32;

    Key::alt: fn(Key) -> Chord;
    Key::ctrl: fn(Key) -> Chord;
    Key::encode: fn(Key) -> Vec<u8>;
    Key::shift: fn(Key) -> Chord;

    Link::closed: fn(&Link) -> bool;
    Link::id: fn(&Link) -> Option<&str>;
    Link::label: fn(&Link) -> Option<&str>;
    Link::uri: fn(&Link) -> &str;

    Location::col: fn(Location) -> u16;
    Location::is_in_history: fn(Location) -> bool;
    Location::is_on_screen: fn(Location) -> bool;

    MouseButton::alt: fn(MouseButton) -> MouseChord;
    MouseButton::ctrl: fn(MouseButton) -> MouseChord;
    MouseButton::shift: fn(MouseButton) -> MouseChord;

    MouseChord::alt: fn(MouseChord) -> MouseChord;
    MouseChord::ctrl: fn(MouseChord) -> MouseChord;
    MouseChord::shift: fn(MouseChord) -> MouseChord;

    MouseModes::contains: fn(MouseModes, MouseMode) -> bool;
    MouseModes::is_empty: fn(MouseModes) -> bool;
    MouseModes::len: fn(MouseModes) -> usize;

    Recorder::stop: fn(Recorder) -> Result<Recording>;

    Recording::dropped: fn(&Recording) -> u64;
    Recording::duration: fn(&Recording) -> Duration;
    Recording::frames: fn(&Recording) -> &[(Duration, Screen)];
    Recording::is_empty: fn(&Recording) -> bool;
    Recording::len: fn(&Recording) -> usize;
    Recording::to_asciicast: fn(&Recording) -> String;
    Recording::write_asciicast: fn(&Recording, &'static Path) -> std::io::Result<()>;

    Screen::alternate_screen: fn(&Screen) -> bool;
    Screen::application_cursor: fn(&Screen) -> bool;
    Screen::bells: fn(&Screen) -> u64;
    Screen::bracketed_paste: fn(&Screen) -> bool;
    Screen::cell: fn(&Screen, u16, u16) -> Option<&Cell>;
    Screen::clipboard: fn(&Screen) -> Option<&Clipboard>;
    Screen::cols: fn(&Screen) -> u16;
    Screen::contains: fn(&Screen, &str) -> bool;
    Screen::cursor: fn(&Screen) -> (u16, u16, bool);
    Screen::cursor_blink: fn(&Screen) -> Option<bool>;
    Screen::cursor_shape: fn(&Screen) -> CursorShape;
    Screen::cursor_visible: fn(&Screen) -> bool;
    Screen::diff: fn(&Screen, &Screen) -> ScreenDiff;
    Screen::find: fn(&Screen, &str) -> Option<(u16, u16)>;
    Screen::find_all: fn(&Screen, &str) -> Vec<(u16, u16)>;
    Screen::find_all_styled: fn(&Screen, &str, AskCell) -> Vec<(u16, u16)>;
    Screen::find_by: fn(&Screen, AskCell) -> Option<(u16, u16)>;
    Screen::focus_events: fn(&Screen) -> bool;
    Screen::full_text: fn(&Screen) -> String;
    Screen::graphics: fn(&Screen) -> GraphicsSeen;
    Screen::insert_mode: fn(&Screen) -> bool;
    Screen::line_wrap: fn(&Screen) -> bool;
    Screen::links: fn(&Screen) -> &[Link];
    Screen::locate: fn(&Screen, &str) -> Option<Location>;
    Screen::logical_text: fn(&Screen) -> String;
    Screen::mask_cells: fn(&Screen, AskCell) -> Screen;
    Screen::mask_matching: fn(&Screen, &str, char) -> Screen;
    Screen::mask_rect: fn(&Screen, Range<u16>, Range<u16>) -> Screen;
    Screen::mouse_mode: fn(&Screen) -> MouseMode;
    Screen::mouse_modes: fn(&Screen) -> MouseModes;
    Screen::parse: fn(&str) -> Result<Screen>;
    Screen::rect_text: fn(&Screen, Range<u16>, Range<u16>) -> String;
    Screen::repaints: fn(&Screen) -> u64;
    Screen::row_text: fn(&Screen, u16) -> String;
    Screen::row_wrapped: fn(&Screen, u16) -> bool;
    Screen::rows: fn(&Screen) -> u16;
    Screen::runs_where: fn(&Screen, AskCell) -> Vec<Run>;
    Screen::scrollback_cell: fn(&Screen, usize, u16) -> Option<&Cell>;
    Screen::scrollback_rows: fn(&Screen) -> usize;
    Screen::scrollback_text: fn(&Screen) -> String;
    Screen::size: fn(&Screen) -> (u16, u16);
    Screen::styled_scrollback: fn(&Screen) -> bool;
    Screen::text: fn(&Screen) -> String;
    Screen::title: fn(&Screen) -> &str;
    Screen::to_ansi: fn(&Screen) -> String;
    Screen::to_html: fn(&Screen) -> String;
    Screen::to_svg: fn(&Screen) -> String;
    Screen::unsupported: fn(&Screen) -> Unsupported<'_>;
    Screen::visual_bells: fn(&Screen) -> u64;
    Screen::with_styles: fn(&Screen) -> ScreenWithStyles<'_>;

    ScreenDiff::is_empty: fn(&ScreenDiff) -> bool;

    Scroll::alt: fn(Scroll) -> ScrollChord;
    Scroll::ctrl: fn(Scroll) -> ScrollChord;
    Scroll::shift: fn(Scroll) -> ScrollChord;

    ScrollChord::alt: fn(ScrollChord) -> ScrollChord;
    ScrollChord::ctrl: fn(ScrollChord) -> ScrollChord;
    ScrollChord::shift: fn(ScrollChord) -> ScrollChord;

    Terminal::builder: fn() -> TerminalBuilder;
    Terminal::click: fn(&mut Terminal, u16, u16) -> Result<()>;
    Terminal::click_with: fn(&mut Terminal, MouseButton, u16, u16) -> Result<()>;
    Terminal::click_with: fn(&mut Terminal, MouseChord, u16, u16) -> Result<()>;
    Terminal::drag: fn(&mut Terminal, MouseButton, u16, u16, u16, u16) -> Result<()>;
    Terminal::drag: fn(&mut Terminal, MouseChord, u16, u16, u16, u16) -> Result<()>;
    Terminal::focus_in: fn(&mut Terminal) -> Result<()>;
    Terminal::focus_out: fn(&mut Terminal) -> Result<()>;
    Terminal::frame_timings: fn(&Terminal) -> Vec<FrameTiming>;
    Terminal::mouse_down: fn(&mut Terminal, MouseButton, u16, u16) -> Result<()>;
    Terminal::mouse_down: fn(&mut Terminal, MouseChord, u16, u16) -> Result<()>;
    Terminal::mouse_move: fn(&mut Terminal, u16, u16) -> Result<()>;
    Terminal::mouse_up: fn(&mut Terminal, MouseButton, u16, u16) -> Result<()>;
    Terminal::mouse_up: fn(&mut Terminal, MouseChord, u16, u16) -> Result<()>;
    Terminal::paste: fn(&mut Terminal, &str) -> Result<()>;
    Terminal::pid: fn(&Terminal) -> Option<u32>;
    Terminal::record: fn(&mut Terminal) -> Recorder;
    Terminal::resize: fn(&mut Terminal, u16, u16) -> Result<()>;
    Terminal::resize_and_wait: fn(&mut Terminal, u16, u16, Ask) -> Result<Screen>;
    Terminal::resize_and_wait_for: fn(&mut Terminal, u16, u16, Ask, Duration) -> Result<Screen>;
    Terminal::screen: fn(&Terminal) -> Screen;
    Terminal::scroll: fn(&mut Terminal, u16, u16, Scroll) -> Result<()>;
    Terminal::scroll_with: fn(&mut Terminal, Scroll, u16, u16) -> Result<()>;
    Terminal::scroll_with: fn(&mut Terminal, ScrollChord, u16, u16) -> Result<()>;
    Terminal::send: fn(&mut Terminal, Key) -> Result<()>;
    Terminal::send: fn(&mut Terminal, Chord) -> Result<()>;
    Terminal::send_after: fn(&mut Terminal, Duration, Key) -> Result<()>;
    Terminal::send_after: fn(&mut Terminal, Duration, Chord) -> Result<()>;
    Terminal::send_str: fn(&mut Terminal, &str) -> Result<()>;
    Terminal::snapshot_after: fn(&mut Terminal, Ask) -> Result<Screen>;
    Terminal::snapshot_after_for: fn(&mut Terminal, Ask, Duration) -> Result<Screen>;
    Terminal::wait_exit: fn(&mut Terminal) -> Result<ExitStatus>;
    Terminal::wait_exit_for: fn(&mut Terminal, Duration) -> Result<ExitStatus>;
    Terminal::wait_frame: fn(&mut Terminal, Ask) -> Result<Screen>;
    Terminal::wait_frame_for: fn(&mut Terminal, Ask, Duration) -> Result<Screen>;
    Terminal::wait_idle: fn(&mut Terminal, Duration) -> Result<Screen>;
    Terminal::wait_idle_for: fn(&mut Terminal, Duration, Duration) -> Result<Screen>;
    Terminal::wait_stable: fn(&mut Terminal, Duration) -> Result<Screen>;
    Terminal::wait_stable_for: fn(&mut Terminal, Duration, Duration) -> Result<Screen>;
    Terminal::wait_until: fn(&mut Terminal, Ask) -> Result<Screen>;
    Terminal::wait_until_for: fn(&mut Terminal, Ask, Duration) -> Result<Screen>;

    TerminalBuilder::answer_queries: fn(TerminalBuilder, bool) -> TerminalBuilder;
    TerminalBuilder::arg: fn(TerminalBuilder, &'static str) -> TerminalBuilder;
    TerminalBuilder::args: fn(TerminalBuilder, [&'static str; 2]) -> TerminalBuilder;
    TerminalBuilder::background_rgb: fn(TerminalBuilder, u8, u8, u8) -> TerminalBuilder;
    TerminalBuilder::capture_graphics: fn(TerminalBuilder, usize) -> TerminalBuilder;
    TerminalBuilder::cell_size: fn(TerminalBuilder, u16, u16) -> TerminalBuilder;
    TerminalBuilder::current_dir: fn(TerminalBuilder, &'static Path) -> TerminalBuilder;
    TerminalBuilder::env: fn(TerminalBuilder, &'static str, &'static str) -> TerminalBuilder;
    TerminalBuilder::env_clear: fn(TerminalBuilder) -> TerminalBuilder;
    TerminalBuilder::envs: fn(TerminalBuilder, [(&'static str, &'static str); 2]) -> TerminalBuilder;
    TerminalBuilder::foreground_rgb: fn(TerminalBuilder, u8, u8, u8) -> TerminalBuilder;
    TerminalBuilder::graphics: fn(TerminalBuilder, Graphics) -> TerminalBuilder;
    TerminalBuilder::record_budget: fn(TerminalBuilder, usize) -> TerminalBuilder;
    TerminalBuilder::scrollback: fn(TerminalBuilder, usize) -> TerminalBuilder;
    TerminalBuilder::scrollback_styles: fn(TerminalBuilder, bool) -> TerminalBuilder;
    TerminalBuilder::size: fn(TerminalBuilder, u16, u16) -> TerminalBuilder;
    TerminalBuilder::spawn: fn(TerminalBuilder, &'static str) -> Result<Terminal>;
    TerminalBuilder::timeout: fn(TerminalBuilder, Duration) -> TerminalBuilder;

    Unsupported::contains: fn(&Unsupported<'static>, &str) -> bool;
    Unsupported::is_empty: fn(&Unsupported<'static>) -> bool;
    Unsupported::len: fn(&Unsupported<'static>) -> usize;
    Unsupported::overflow: fn(&Unsupported<'static>) -> u64;
}

#[cfg(feature = "regex")]
signatures! {
    Screen::find_all_matches: fn(&Screen, &regex::Regex) -> Vec<(u16, u16, String)>;
    Screen::find_match: fn(&Screen, &regex::Regex) -> Option<(u16, u16, String)>;
    Screen::mask_matches: fn(&Screen, &regex::Regex, char) -> Screen;
    Screen::matches: fn(&Screen, &regex::Regex) -> bool;
    Terminal::wait_until_matches: fn(&mut Terminal, &regex::Regex) -> Result<Screen>;
    Terminal::wait_until_matches_for: fn(&mut Terminal, &regex::Regex, Duration) -> Result<Screen>;
}

#[cfg(feature = "decode")]
signatures! {
    Bitmap::colours: fn(&Bitmap) -> Vec<([u8; 4], u32)>;
    Bitmap::height: fn(&Bitmap) -> u32;
    Bitmap::pixel: fn(&Bitmap, u32, u32) -> Option<[u8; 4]>;
    Bitmap::width: fn(&Bitmap) -> u32;
    GraphicsPayload::decode: fn(&GraphicsPayload) -> Result<Bitmap, DecodeError>;
}

#[cfg(unix)]
signatures! {
    Terminal::signal: fn(&mut Terminal, termlens::Signal) -> Result<()>;
}

// What an iterator gives has no name to write above.
const _: fn(MouseModes) -> Option<MouseMode> = |modes| MouseModes::iter(modes).next();
const _: fn(&ScreenDiff) -> Option<(u16, u16, &Cell, &Cell)> = |d| ScreenDiff::cells(d).next();
const _: fn(&ScreenDiff) -> Option<u16> = |d| ScreenDiff::changed_rows(d).next();
const _: fn(&ScreenDiff) -> Option<(u16, &str, &str)> = |d| ScreenDiff::style_changes(d).next();
const _: for<'a> fn(&Unsupported<'a>) -> Option<&'a str> = |u| Unsupported::iter(u).next();
const _: fn(&Unsupported<'_>) -> usize = |u| Unsupported::iter(u).len();
const _: fn(Unsupported<'static>) -> Option<&'static str> = |u| u.into_iter().next();

// The fields.
const _: fn(Style) -> [Color; 2] = |s| [s.fg, s.bg];
const _: fn(Style) -> [bool; 8] = |s| {
    [
        s.bold,
        s.dim,
        s.italic,
        s.underline,
        s.blink,
        s.reverse,
        s.conceal,
        s.strikethrough,
    ]
};
const _: fn(Run) -> (u16, Range<u16>, String) = |run| (run.row, run.cols, run.text);

const _: fn(Error) -> Option<(String, Duration, Screen)> = |error| match error {
    Error::Timeout {
        waiting_for,
        timeout,
        screen,
        ..
    } => Some((waiting_for, timeout, screen)),
    _ => None,
};
const _: fn(Error) -> Option<(String, Screen)> = |error| match error {
    Error::Eof {
        waiting_for: text,
        screen,
        ..
    }
    | Error::Emulator {
        detail: text,
        screen,
        ..
    } => Some((text, screen)),
    _ => None,
};
const _: fn(Error) -> Option<(Box<str>, Screen)> = |error| match error {
    Error::Write { what, screen, .. } => Some((what, screen)),
    _ => None,
};
const _: fn(Error) -> Option<(String, String)> = |error| match error {
    Error::Spawn {
        command, reason, ..
    } => Some((command, reason)),
    _ => None,
};
const _: fn(Error) -> Option<(String, Option<usize>)> = |error| match error {
    Error::Parse { message, line, .. } => Some((message, line)),
    Error::Input { message, .. } | Error::Pty { message, .. } | Error::Size { message, .. } => {
        Some((message, None))
    }
    _ => None,
};
const _: fn(Error) -> Option<std::io::Error> = |error| match error {
    Error::Io(error) => Some(error),
    _ => None,
};

// The variants, with what they hold.
const _: [Color; 3] = [
    Color::Default,
    Color::Indexed(1_u8),
    Color::Rgb(1_u8, 2_u8, 3_u8),
];
const _: [CursorShape; 4] = [
    CursorShape::Default,
    CursorShape::Block,
    CursorShape::Underline,
    CursorShape::Bar,
];
const _: [Graphics; 3] = [Graphics::None, Graphics::Kitty, Graphics::Sixel];
const _: [GraphicsAction; 5] = [
    GraphicsAction::Transmit,
    GraphicsAction::TransmitAndPlace,
    GraphicsAction::Place,
    GraphicsAction::Delete,
    GraphicsAction::Other,
];
const _: [GraphicsFormat; 5] = [
    GraphicsFormat::Rgb,
    GraphicsFormat::Rgba,
    GraphicsFormat::Png,
    GraphicsFormat::Sixel,
    GraphicsFormat::Other(1_u32),
];
const _: [GraphicsProtocol; 2] = [GraphicsProtocol::Kitty, GraphicsProtocol::Sixel];
const _: [GraphicsTransmission; 5] = [
    GraphicsTransmission::Direct,
    GraphicsTransmission::File,
    GraphicsTransmission::TempFile,
    GraphicsTransmission::SharedMemory,
    GraphicsTransmission::Other(1_u8),
];
const _: [Key; 20] = [
    Key::Char('a'),
    Key::Ctrl('a'),
    Key::Alt('a'),
    Key::F(1_u8),
    Key::Enter,
    Key::Esc,
    Key::Tab,
    Key::BackTab,
    Key::Backspace,
    Key::Insert,
    Key::Delete,
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
    Key::Char(' '),
];
const _: [Location; 2] = [
    Location::Screen {
        row: 1_u16,
        col: 1_u16,
    },
    Location::History {
        row: 1_usize,
        col: 1_u16,
    },
];
const _: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
const _: [MouseMode; 5] = [
    MouseMode::None,
    MouseMode::Press,
    MouseMode::PressRelease,
    MouseMode::ButtonMotion,
    MouseMode::AnyMotion,
];
const _: [Scroll; 4] = [Scroll::Up, Scroll::Down, Scroll::Left, Scroll::Right];
#[cfg(unix)]
const _: [termlens::Signal; 7] = [
    termlens::Signal::Hup,
    termlens::Signal::Int,
    termlens::Signal::Quit,
    termlens::Signal::Term,
    termlens::Signal::Kill,
    termlens::Signal::Usr1,
    termlens::Signal::Usr2,
];
#[cfg(feature = "decode")]
const _: fn(DecodeError) -> Option<&'static str> = |error| match error {
    DecodeError::Malformed(why) | DecodeError::TooLarge(why) | DecodeError::Unsupported(why) => {
        Some(why)
    }
    _ => None,
};
#[cfg(feature = "decode")]
const _: [DecodeError; 2] = [
    DecodeError::NotCaptured,
    DecodeError::NoImage(GraphicsAction::Delete),
];

/// A function that has no line above could change its types unseen.
#[test]
fn every_public_function_has_a_line() {
    let here: String = include_str!("signatures.rs").split_whitespace().collect();
    let mut missing = Vec::new();
    let mut seen = 0;
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("the sources of this package") {
            let path = entry.expect("a file").path();
            // The emulator is a private module, and nobody outside sees it.
            if path.is_dir() && !path.ends_with("vt") {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("a source file");
                for function in public_functions(&text) {
                    seen += 1;
                    let line = [format!("{function}:"), format!("{function}(")];
                    if !line.iter().any(|line| here.contains(line)) {
                        missing.push(function);
                    }
                }
            }
        }
    }
    assert!(seen >= 196, "only {seen} public functions found");
    assert!(
        missing.is_empty(),
        "no line in tests/signatures.rs for {missing:?}"
    );
}

/// Each `pub fn` of a source file, as `Type::function`.
fn public_functions(text: &str) -> Vec<String> {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let name = |text: &str| text.chars().take_while(|c| is_name(*c)).collect::<String>();
    let mut of = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("impl") {
            // `impl<'a> Type<'a> {`
            let rest = match rest.strip_prefix('<') {
                Some(generic) => generic.split_once('>').map_or("", |(_, rest)| rest),
                None => rest,
            };
            of = name(rest.trim_start());
        }
        let line = line.trim_start();
        let function = line
            .strip_prefix("pub fn ")
            .or(line.strip_prefix("pub const fn "));
        if let Some(function) = function {
            out.push(format!("{of}::{}", name(function)));
        }
    }
    out
}
