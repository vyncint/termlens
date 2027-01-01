//! Headless PTY test harness for CLI/TUI applications.
//!
//! <img src="https://raw.githubusercontent.com/vyncint/termlens/main/docs/images/myapp.svg" width="478" alt="A terminal with a list of three tasks. The first one, Buy milk, is highlighted. The line below the list names the keys.">
//!
//! `termlens` spawns your program in a **real pseudo-terminal**, feeds its
//! output through a **VT emulator** into an in-memory **screen grid**, and
//! lets tests **assert and snapshot on the rendered screen** instead of raw
//! bytes — Playwright for the terminal.
//!
//! - It is *not* an expect-style stream matcher (see `rexpect`/`expectrl`).
//! - It is *not* an SVG transcript generator for docs (see `term-transcript`).
//! - It *is*: real PTY + emulated screen + snapshot assertions.
//!
//! # Example
//!
//! ```
//! use std::time::Duration;
//! use termlens::{Key, Terminal};
//!
//! # fn main() -> termlens::Result<()> {
//! let mut t = Terminal::builder()
//!     .size(80, 24)
//!     .env("TERM", "xterm-256color") // the default; shown for completeness
//!     .timeout(Duration::from_secs(10))
//!     .args(["-c", r#"read line; echo "got: $line"; read quit"#])
//!     .spawn("sh")?;
//!
//! t.send_str("hello")?;
//! t.send(Key::Enter)?;
//! t.wait_until(|screen| screen.contains("got: hello"))?;
//!
//! t.send(Key::Enter)?; // release `read quit`; the script finishes
//! let status = t.wait_exit()?;
//! assert!(status.success());
//! # Ok(())
//! # }
//! ```
//!
//! Every `wait_*` call runs under a deadline — the builder's
//! [`timeout`](TerminalBuilder::timeout) (default 5s) or a per-call one
//! ([`wait_until_for`](Terminal::wait_until_for) and friends) — and a
//! timeout error [embeds the screen](Error::Timeout) so a CI log alone
//! shows what the application was displaying. A background reader thread
//! drains the PTY continuously — no output is lost between waits — and
//! answers the queries a real terminal answers, so capability-probing apps
//! run instead of hanging.
//!
//! Where the application brackets its repaints in DEC 2026 synchronized
//! updates, [`wait_frame`](Terminal::wait_frame) evaluates predicates only
//! on **complete frames** and returns the one it matched — never a torn
//! repaint, and each call observes a frame no earlier call did. Content
//! that scrolls off the top is retained as well, so
//! [`full_text`](Screen::full_text) answers "this reached the terminal"
//! without the test having to know which region currently holds it.
//!
//! Input is mode-aware: [mouse clicks](Terminal::click),
//! [pastes](Terminal::paste), modifier [chords](Chord), and cursor keys
//! are encoded exactly as the application configured its terminal — and a
//! [drag](Terminal::drag) reports one motion per cell crossed, so an
//! application that acts along the path sees the path. [Focus
//! events](Terminal::focus_out) go the other way, reaching an application
//! that enabled mode 1004 so the unfocused branch of a UI can be driven at
//! all. The terminal's out-of-band state — the window title, the
//! alternate-screen flag, the input modes, the last `OSC 52`
//! [clipboard](Screen::clipboard) write, the
//! [cursor shape](Screen::cursor_shape) the application asked for, and the
//! `OSC 8` [hyperlinks](Screen::links) it emitted — is readable from every
//! [`Screen`] as plain accessors. Both of those last two leave the grid
//! identical: a bar cursor and a block cursor draw the same cells, and a
//! hyperlink's label renders as ordinary text with its URL nowhere on the
//! screen, so a test asserting a link used to pass against an application
//! that emitted none.
//!
//! Behaviour that leaves the screen **identical** is assertable too, which
//! no content predicate can manage: [`repaints`](Screen::repaints) counts
//! completed frames (so "one input became four repaints" is catchable),
//! [`bells`](Screen::bells) counts `BEL`, and
//! [`graphics`](Screen::graphics) counts the inline images an application
//! transmitted — often to assert that it transmitted *none*.
//! [`frame_timings`](Terminal::frame_timings) adds what each repaint cost,
//! so a suite can hold a performance line as well as a correctness one.
//!
//! Needles are matched by what the terminal draws rather than by how it is
//! spelled: [`contains`](Screen::contains) and [`find`](Screen::find) compare
//! whole characters, both sides folded to NFC, so a needle typed in an
//! editor finds text an application normalized the other way, and no `e` is
//! found where the screen shows `é`. The grid keeps exactly the codepoints
//! the application sent.
//!
//! With the default `insta` feature, snapshot-test whole screens — after
//! waiting for what the application paints and for the picture to hold
//! still, which [`snapshot_after`](Terminal::snapshot_after) does in one
//! call:
//!
//! ```no_run
//! # fn main() -> termlens::Result<()> {
//! # let mut t = termlens::Terminal::builder().spawn("true")?;
//! let screen = t.snapshot_after(|s| s.contains("Ready"))?;
//! #[cfg(feature = "insta")]
//! insta::assert_snapshot!(screen); // or termlens::assert_screen_snapshot!(screen)
//! # Ok(())
//! # }
//! ```
//!
//! Testing a binary of your own package? [`bin!`] spawns
//! `CARGO_BIN_EXE_<name>` under the harness defaults — a fixed grid, a
//! cleared environment, a deadline — with builder calls after the name to
//! override any of them.
//!
//! Ten complete tests to copy, from a command that prints something to a
//! crash, are in the
//! [cookbook](https://github.com/vyncint/termlens/blob/main/docs/COOKBOOK.md).
//! What a failed test prints, what it means and what to do are in
//! ["When a test fails"](https://github.com/vyncint/termlens/blob/main/docs/WHEN-A-TEST-FAILS.md).
//! Keys, coordinate orders, colour numbers, environment variables and defaults
//! are on one page, the
//! [cheat sheet](https://github.com/vyncint/termlens/blob/main/docs/CHEATSHEET.md).

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

mod console;
mod emu;
mod error;
mod graphics;
mod intake;
mod keys;
mod output;
mod screen;
mod spawn;
mod stillness;
mod terminal;
mod utf8;
// `pub` as upstream wrote it, so that the two are easy to compare.
#[allow(unreachable_pub)]
mod vt;
mod wait;
mod width;

pub use error::{Error, Result};
#[cfg(feature = "decode")]
#[cfg_attr(docsrs, doc(cfg(feature = "decode")))]
pub use graphics::{Bitmap, DecodeError};
pub use graphics::{
    GraphicsAction, GraphicsFormat, GraphicsPayload, GraphicsProtocol, GraphicsSeen,
    GraphicsTransmission,
};
pub use keys::{Chord, Input, Key};
pub use screen::{
    Cell, Clipboard, Color, CursorShape, Link, Location, MouseMode, MouseModes, Run, Screen,
    ScreenDiff, ScreenWithStyles, Style, Unsupported, UnsupportedIter,
};
#[cfg(unix)]
pub use terminal::Signal;
pub use terminal::{
    ExitStatus, FrameTiming, Graphics, MouseButton, MouseChord, Recorder, Recording, Scroll,
    ScrollChord, Terminal, TerminalBuilder,
};

/// What [`assert_screen_snapshot!`] snapshots: a [`Terminal`], settled, or a
/// [`Screen`] as it is. Implemented for `&mut Terminal` and `&Screen`, so the
/// macro's method-call syntax borrows a `Terminal` mutably and a `Screen`
/// immutably — whichever it was handed.
#[doc(hidden)]
pub trait SnapshotSource {
    /// The screen to snapshot. `after` is the predicate to wait for first;
    /// a [`Screen`] is already one instant, so it refuses one.
    #[track_caller]
    fn screen_for_snapshot(self, after: Option<&mut dyn FnMut(&Screen) -> bool>) -> Result<Screen>;
}

impl SnapshotSource for &mut Terminal {
    // So that a failed wait names the line of the macro.
    #[track_caller]
    fn screen_for_snapshot(self, after: Option<&mut dyn FnMut(&Screen) -> bool>) -> Result<Screen> {
        match after {
            Some(predicate) => self.snapshot_after(|screen| predicate(screen)),
            None => self.wait_stable(std::time::Duration::from_millis(100)),
        }
    }
}

impl SnapshotSource for &Screen {
    fn screen_for_snapshot(self, after: Option<&mut dyn FnMut(&Screen) -> bool>) -> Result<Screen> {
        if after.is_some() {
            return Err(Error::input(
                "assert_screen_snapshot!(screen, after = …): a Screen is already one instant, \
                 so there is nothing to wait for — pass the Terminal instead"
                    .to_owned(),
            ));
        }
        Ok(self.clone())
    }
}

/// Re-export of [`insta`](https://insta.rs) (feature `insta`, on by
/// default), so [`assert_screen_snapshot!`] always agrees with the `insta`
/// version doing the snapshotting.
#[cfg(feature = "insta")]
#[cfg_attr(docsrs, doc(cfg(feature = "insta")))]
pub use insta;

/// Snapshot a terminal's screen the way a TUI snapshot has to be taken:
/// **settled**, **with its styles**, through [`insta::assert_snapshot!`].
///
/// ```no_run
/// # fn main() -> termlens::Result<()> {
/// # let mut t = termlens::Terminal::builder().spawn("true")?;
/// termlens::assert_screen_snapshot!(t);                                  // settle 100ms, styles on
/// termlens::assert_screen_snapshot!(t, styles = false);                  // text only
/// termlens::assert_screen_snapshot!(t, after = |s| s.contains("Ready")); // wait for it, then settle
/// termlens::assert_screen_snapshot!(t.screen());                         // a Screen you already hold
/// termlens::assert_screen_snapshot!(t, @"");                             // inline, filled by `cargo insta review`
/// termlens::assert_screen_snapshot!(t, after = |s| s.contains("Ready"), styles = false, @"");
/// # Ok(())
/// # }
/// ```
///
/// # The three decisions it makes
///
/// A snapshot of a TUI needs three decisions every time, and forgetting any
/// one produces a test that passes for the wrong reason:
///
/// 1. **Wait for the picture to settle.** `wait_until(pred)` guarantees the
///    bytes that made `pred` true were processed — and nothing more. A
///    repaint has no end marker, so the predicate can fire on a half-painted
///    screen, including half a row. Given a [`Terminal`], this macro takes
///    the screen after it has held still for 100 ms
///    ([`wait_stable`](Terminal::wait_stable)); with `after = pred` it waits
///    for the predicate first and then for the stillness
///    ([`snapshot_after`](Terminal::snapshot_after)). Name the *last* thing
///    the application paints; `docs/DESIGN.md` §2 says why. The 100 ms count
///    from the last change or the last input, whichever came later, and not
///    before the program has drawn something: a snapshot right after a key
///    shows what the key did, if the program answers within that time.
/// 2. **Snapshot the styles, not only the text.** A TUI regression is as often
///    a colour as a character — a highlight on the wrong row, a masked field
///    printed in clear — and the text rendering cannot see either. Styles are
///    on by default; `styles = false` is the text-only snapshot.
/// 3. **Snapshot one instant.** Every accessor of the [`Screen`] the macro
///    records reads the same snapshot, so what insta shows is one consistent
///    picture, never two waits' worth.
///
/// A predicate given by name is borrowed, not moved, so one predicate can
/// serve several snapshots and still be called after them. One that only
/// reads needs no `mut` binding; an `FnMut`, which changes what it
/// captures, needs `let mut`, as calling it directly would.
///
/// Given a [`Screen`] instead of a terminal, the macro records it as it is
/// (`after =` is refused: an instant has nothing to wait for). Failures come
/// from insta unchanged; review them with `cargo insta review`. The macro
/// uses `?`, so the test returns [`Result`], as every test should: a failed
/// wait then ends it with its message and the screen printed ([`Error`]
/// shows how that looks).
///
/// `insta::assert_snapshot!(t.screen())` remains the low-level spelling for
/// a screen already waited for by hand.
#[cfg(feature = "insta")]
#[cfg_attr(docsrs, doc(cfg(feature = "insta")))]
#[macro_export]
macro_rules! assert_screen_snapshot {
    ($source:expr $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!($source, styles = true $(, @$inline)?)
    };
    ($source:expr, styles = $styles:expr $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!(
            @capture $source, ::core::option::Option::None, $styles $(, @$inline)?
        )
    };
    // A predicate named by a bare binding is called through a closure,
    // which borrows it only as far as calling it needs: shared when it only
    // reads, so the binding need not be `mut` (#852), mutably when it is an
    // `FnMut`. Either way the binding is the caller's again afterwards, as
    // 0.11.11's `&mut` borrow left it, so one predicate can serve several
    // snapshots and be called after them.
    ($source:expr, after = $after:ident $(, styles = $styles:expr)? $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!(
            $source,
            after = |__screen: &$crate::Screen| -> bool { $after(__screen) }
            $(, styles = $styles)? $(, @$inline)?
        )
    };
    ($source:expr, after = $after:expr $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!($source, after = $after, styles = true $(, @$inline)?)
    };
    ($source:expr, after = $after:expr, styles = $styles:expr $(, @$inline:literal)? $(,)?) => {{
        // Any other expression is evaluated once, into a temporary the
        // snapshot borrows; the `dyn` type is what a closure literal takes
        // its parameter type from.
        let __after: &mut dyn ::core::ops::FnMut(&$crate::Screen) -> bool = &mut $after;
        $crate::assert_screen_snapshot!(
            @capture $source, ::core::option::Option::Some(__after), $styles $(, @$inline)?
        )
    }};
    // The two options in the other order.
    ($source:expr, styles = $styles:expr, after = $after:ident $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!($source, after = $after, styles = $styles $(, @$inline)?)
    };
    ($source:expr, styles = $styles:expr, after = $after:expr $(, @$inline:literal)? $(,)?) => {
        $crate::assert_screen_snapshot!($source, after = $after, styles = $styles $(, @$inline)?)
    };
    (@capture $source:expr, $after:expr, $styles:expr $(, @$inline:literal)?) => {{
        use $crate::SnapshotSource as _;
        let __screen = ($source).screen_for_snapshot($after)?;
        // Choose the display before calling insta so it sees a single
        // inline literal even when the style choice is made at runtime.
        let __styled = __screen.with_styles();
        let __value: &dyn ::core::fmt::Display = if $styles { &__styled } else { &__screen };
        $crate::assert_screen_snapshot!(@assert __value, stringify!($source) $(, @$inline)?)
    }};
    (@assert $value:expr, $expression:expr, @$inline:literal) => {
        $crate::insta::assert_snapshot!($value, $expression, @$inline)
    };
    (@assert $value:expr, $expression:expr) => {
        $crate::insta::assert_snapshot!(
            ::core::option::Option::None::<::std::string::String>,
            $value,
            $expression
        )
    };
}

/// Spawn one of this package's binaries under the harness defaults.
///
/// `termlens::bin!("myapp")` is the chain every integration test of a
/// binary starts from:
///
/// ```ignore
/// Terminal::builder()
///     .size(80, 24)                       // a fixed grid, so snapshots are stable
///     .env_clear()                        // none of your variables reach the app
///     .timeout(Duration::from_secs(5))    // a hang is a readable failure, not a stuck job
///     .spawn(env!("CARGO_BIN_EXE_myapp"))
/// ```
///
/// Any builder method can follow the name as a call, and later calls
/// override the defaults:
///
/// ```ignore
/// let mut t = termlens::bin!("myapp")?;
/// let mut t = termlens::bin!("myapp", size(120, 40), env("NO_COLOR", "1"))?;
/// let mut t = termlens::bin!("myapp", timeout(Duration::from_secs(30)), args(["--fast"]))?;
/// ```
///
/// The app finds your home folder without `HOME` too, because the system
/// knows it. Give one that keeps settings there a folder of its own, with
/// `env("HOME", dir)`, or the test depends on what you have saved.
///
/// The test has to be in a file under `tests/`, not in `src/`, and in the
/// package the program belongs to: Cargo says where the program is, in
/// `CARGO_BIN_EXE_<name>`, only to integration tests and benchmarks.
/// Anywhere else, and for a misspelled name, this is a compile error that
/// says so. The examples above are not compiled as doctests for the same
/// reason.
/// To spawn a program that is not one of your own binaries, or with
/// different defaults, use [`Terminal::builder`] directly — the macro adds
/// nothing else.
#[macro_export]
macro_rules! bin {
    ($name:literal $(, $method:ident $args:tt)* $(,)?) => {
        $crate::Terminal::builder()
            .size(80, 24)
            .env_clear()
            .timeout(::std::time::Duration::from_secs(5))
            $(.$method $args)*
            .spawn(::std::env!(
                ::std::concat!("CARGO_BIN_EXE_", $name),
                // Cargo's own advice for a missing variable, `std::env::var`,
                // leads nowhere here (#1016).
                ::std::concat!(
                    "termlens::bin!(\"",
                    $name,
                    "\") finds no program of that name. Two usual reasons: the test is not in \
                     a file under tests/ (it cannot be in src/), or this package has no \
                     program called \"",
                    $name,
                    "\". For any other program use Terminal::builder().spawn(path)."
                )
            ))
    };
}
