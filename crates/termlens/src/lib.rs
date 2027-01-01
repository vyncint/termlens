//! Tests for programs that run in a terminal: full-screen apps, prompts, command line
//! tools.
//!
//! <img src="https://raw.githubusercontent.com/vyncint/termlens/v0.12.0/docs/images/myapp.svg" width="478" alt="A terminal with a list of three tasks. The first one, Buy milk, is highlighted. The line below the list names the keys.">
//!
//! termlens starts your program in a real terminal that nobody sees. The test presses
//! keys, waits for what should come, and looks at the screen as a user would.
//!
//! # A first test
//!
//! ```
//! use termlens::{Key, Terminal};
//!
//! # fn main() -> termlens::Result<()> {
//! let mut t = Terminal::builder()
//!     .size(80, 24)
//!     .args(["-c", r#"echo "Your name?"; read name; echo "Hello, $name"; read line"#])
//!     .spawn("sh")?;
//!
//! t.wait_until(|s| s.contains("Your name?"))?; // first the program, then the keys
//! t.send_str("Ada")?;
//! t.send(Key::Enter)?;
//! let screen = t.wait_until(|s| s.contains("Hello, Ada"))?;
//! assert!(!screen.contains("error"));
//!
//! t.send(Key::Enter)?;
//! assert!(t.wait_exit()?.success());
//! # Ok(())
//! # }
//! ```
//!
//! If a wait fails, the test prints the screen as it was. So you see in the log of a CI run
//! what was wrong.
//!
//! # Where to go
//!
//! | I want to | Go to |
//! |---|---|
//! | start a program of my own package | [`bin!`] |
//! | start any other program, with arguments and a folder | [`Terminal::builder`] |
//! | press a key, or type a text | [`send`](Terminal::send), [`send_str`](Terminal::send_str) |
//! | wait for something on the screen | [`wait_until`](Terminal::wait_until) |
//! | compare the whole screen with a saved one | [`assert_screen_snapshot!`] |
//! | find a text, or the selected row | [`find`](Screen::find), [`find_all_styled`](Screen::find_all_styled) |
//! | check a colour | [`cell`](Screen::cell), [`Style`] |
//! | keep a clock out of a snapshot | [`mask_matching`](Screen::mask_matching) |
//! | click, or change the size of the window | [`click`](Terminal::click), [`resize_and_wait`](Terminal::resize_and_wait) |
//! | check how the program ended | [`wait_exit`](Terminal::wait_exit) |
//! | understand why a test failed | [`Error`] |
//!
//! Three pages have nearly everything: [`Terminal`] is what a test does, [`Screen`] is what it
//! sees, and [`TerminalBuilder`] is how the program starts.
//!
//! # What else a test can see
//!
//! - **What a snapshot does not show:** the [title](Screen::title) of the window, a
//!   [link](Screen::links) behind a text, a copy to the [clipboard](Screen::clipboard), the
//!   [shape of the cursor](Screen::cursor_shape), the [bell](Screen::bells) and
//!   [pictures](Screen::graphics).
//! - **Text that has left the screen at the top:** [`full_text`](Screen::full_text).
//! - **Complete pictures only,** in programs that say when one is complete:
//!   [`wait_frame`](Terminal::wait_frame). Then a test can also count them
//!   ([`repaints`](Screen::repaints)), time them ([`frame_timings`](Terminal::frame_timings))
//!   and record them ([`record`](Terminal::record)).
//!
//! The terminal answers the questions that programs ask at the start, for example for its
//! colours or the place of the cursor. So they don't hang.
//!
//! # Documents
//!
//! - [Cookbook](https://github.com/vyncint/termlens/blob/v0.12.0/docs/COOKBOOK.md): eleven complete
//!   tests to copy.
//! - [When a test fails](https://github.com/vyncint/termlens/blob/v0.12.0/docs/WHEN-A-TEST-FAILS.md):
//!   every message, what it means and what to do.
//! - [Cheat sheet](https://github.com/vyncint/termlens/blob/v0.12.0/docs/CHEATSHEET.md): keys,
//!   colours, orders and defaults on one page.
//! - [Limitations](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md): what
//!   cannot be tested, above all on Windows.
//!
//! # Features
//!
//! | Feature | Gives you | On by default |
//! |---|---|---|
//! | `insta` | snapshots with [`assert_screen_snapshot!`] | yes |
//! | `regex` | patterns: `Terminal::wait_until_matches`, `Screen::mask_matches` and others | no |
//! | `serde` | a screen as JSON, and back | no |
//! | `decode` | the pixels of a picture that the program sent | no |

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

mod console;
#[cfg(windows)]
mod ctrl_c;
mod emu;
mod error;
mod graphics;
mod intake;
mod keys;
#[cfg(windows)]
mod library_folders;
#[cfg(windows)]
mod no_box;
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

/// Compares the screen with the saved one, and waits first until the picture is at rest.
///
/// ```no_run
/// # use termlens::assert_screen_snapshot;
/// # fn main() -> termlens::Result<()> {
/// # let mut t = termlens::Terminal::builder().spawn("true")?;
/// assert_screen_snapshot!(t);                                  // as it is, once it is at rest
/// assert_screen_snapshot!(t, after = |s| s.contains("Ready")); // wait for a text first
/// assert_screen_snapshot!(t, styles = false);                  // the text, without its colours
/// assert_screen_snapshot!(t, styles = false, after = |s| s.contains("Ready"));     // or both
/// assert_screen_snapshot!(t.screen());                         // a screen that you have already
/// assert_screen_snapshot!(t, @"");                             // saved here, in the test itself
/// # Ok(())
/// # }
/// ```
///
/// The first run has nothing to compare with, and fails. Look at the screen with
/// `cargo insta review`, and accept it. From then on the test fails when the screen
/// differs. The saved screens are files of [insta](https://insta.rs).
///
/// # What it does for you
///
/// 1. **It waits until nothing has changed for 100 ms,** as
///    [`snapshot_after`](Terminal::snapshot_after) does. So half a picture is not saved.
///    The time counts from the last key too: a snapshot right after a key shows what the key
///    did, if the program answers within that time. With `after = …` it first waits for a
///    text, however long the program takes. Name what is drawn last.
/// 2. **It saves the colours too.** Otherwise nobody notices that the highlight is in another
///    row. `styles = false` leaves them out.
///
/// With a [`Screen`] instead of a [`Terminal`] there is nothing to wait for, so `after = …` is
/// an error there.
///
/// The macro uses `?`, so the test has to return [`termlens::Result`](crate::Result).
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

/// Starts a program of the package that the test belongs to.
///
/// ```ignore
/// let mut t = termlens::bin!("myapp")?;
/// let mut t = termlens::bin!("myapp", args(["--fast"]), env("NO_COLOR", "1"))?;
/// let mut t = termlens::bin!("myapp", size(120, 40), timeout(Duration::from_secs(30)))?;
/// ```
///
/// Without more words the window has 80x24 cells, the environment is empty, and a wait takes
/// 5 seconds at most. After the name you can call all methods of [`TerminalBuilder`], and what
/// you say there counts.
///
/// It is short for:
///
/// ```ignore
/// Terminal::builder()
///     .size(80, 24)
///     .env_clear()
///     .timeout(Duration::from_secs(5))
///     .spawn(env!("CARGO_BIN_EXE_myapp"))
/// ```
///
/// **The program finds your home folder without `HOME` too,** because the system knows it.
/// If it keeps settings there, the test would depend on yours. So give it a folder of its own:
/// `env("HOME", dir)`.
///
/// **The test has to be in a file under `tests/`,** in the package of the program. Only there
/// Cargo says where the program is. Otherwise the test does not compile, and the message says
/// why. For any other program use [`Terminal::builder`].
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
