//! The rendered screen grid: [`Screen`], [`Cell`], [`Style`], [`Color`].
//!
//! A [`Screen`] is an immutable snapshot of the emulated terminal at one
//! moment. It is a cheap-to-clone value type (the grid is behind an [`Arc`]),
//! so errors and assertions can carry whole screens around freely.

use std::borrow::Cow;
use std::fmt;
use std::ops::{Bound, Range, RangeBounds};
use std::sync::Arc;

use crate::graphics::GraphicsSeen;
pub(crate) use history::{HistoryRows, RowLog};

mod diff;
mod history;
mod lent;
mod parse;
mod render;
mod row;
mod search;
#[cfg(feature = "serde")]
mod serde_impl;

pub use diff::ScreenDiff;
pub(crate) use lent::lent;
use row::in_rows;
pub(crate) use row::Row;
use search::Line;

/// A colour of a cell.
///
/// ```
/// # fn main() -> termlens::Result<()> {
/// # use termlens::{Color, Screen};
/// # let s = Screen::parse("size: 5x1  cursor: 0,0\nError\n\nstyles:\n0: 0-4 fg=1")?;
/// assert_eq!(s.cell(0, 0).unwrap().style().fg, Color::Indexed(1)); // red
/// # Ok(())
/// # }
/// ```
///
/// The [cheat sheet](https://github.com/vyncint/termlens/blob/v0.12.0/docs/CHEATSHEET.md) has the
/// numbers of the colours, and the names that ratatui and crossterm give them. Take care with
/// the first eight: "red" is 1 in one library and 9 in another.
///
/// A `match` on it is complete with these three. A terminal knows no others.
#[doc(alias("colour", "foreground", "background", "palette"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Color {
    /// The colour that the terminal uses when the program names none.
    #[default]
    Default,
    /// One of the 256 colours that have a number, for example 1 for red.
    Indexed(u8),
    /// A colour as red, green and blue, each from 0 to 255.
    Rgb(u8, u8, u8),
}

impl fmt::Display for Color {
    /// The word for it in a [saved screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md):
    /// a palette index as decimal (`4`), an RGB colour as `#rrggbb`
    /// (`#1e1e2e`). [`Color::Default`] renders as
    /// `default`, which the block itself never writes — a default-styled
    /// span is omitted, so absence means default — but a message that
    /// prints a cell's colour needs a word for it.
    ///
    /// `Screen::parse` reads the indexed and RGB forms back, so a colour
    /// printed this way round-trips through a saved screen.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Color::Default => f.write_str("default"),
            Color::Indexed(i) => write!(f, "{i}"),
            Color::Rgb(r, g, b) => write!(f, "#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

/// How a cell is drawn: its two colours, bold, underlined, reversed and so on.
///
/// ```
/// # fn main() -> termlens::Result<()> {
/// use termlens::{Color, Screen};
///
/// # let s = Screen::parse("size: 12x1  cursor: 0,0\nError: full\n\nstyles:\n0: 0-5 fg=1 bold")?;
/// let style = s.cell(0, 0).expect("inside the screen").style();
/// assert_eq!(style.fg, Color::Indexed(1)); // red
/// assert!(style.bold && !style.underline);
/// # Ok(())
/// # }
/// ```
///
/// To save the styles of a whole screen, use [`Screen::with_styles`]. To find the selected row
/// by its style, use [`Screen::find_all_styled`] or [`Screen::runs_where`].
///
/// A later version can add a field. So to build one, begin with `Style::default()` and set
/// the fields.
#[doc(alias("attribute", "attributes", "highlight", "colour"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
// An attribute that this build does not know is an error and not skipped, in
// the JSON as in the text format: two screens that differ in nothing else
// would be the same picture (#991). `docs/SNAPSHOT-FORMAT.md` has the rule for
// a new one.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Style {
    /// The colour of the text.
    #[doc(alias("foreground", "colour"))]
    pub fg: Color,
    /// The colour behind the text.
    #[doc(alias("background", "colour"))]
    pub bg: Color,
    // Serde emits fields in declaration order, so this is the JSON key
    // order, and `docs/SNAPSHOT-FORMAT.md` fixes it to SGR order — `blink`
    // before `reverse` is the pair that drifted (#381).
    /// Bold (`SGR 1`). A cell can be dim as well.
    pub bold: bool,
    /// Dim (`SGR 2`), which most terminals draw in a weaker colour. A cell can be bold as well.
    #[doc(alias("faint", "grey"))]
    pub dim: bool,
    /// Italic (`SGR 3`).
    pub italic: bool,
    /// Underlined: with one line (`SGR 4`), with two (`21`), or with a curly, a dotted or a dashed
    /// one (`4:3` to `4:5`). Which of them it is, is not kept.
    #[doc(alias = "underlined")]
    pub underline: bool,
    /// Blinking (`SGR 5` or `6`).
    #[doc(alias = "blinking")]
    pub blink: bool,
    /// The two colours are swapped (`SGR 7`). Many programs show the selected row this way.
    #[doc(alias("highlight", "selected", "selection", "inverse", "standout"))]
    pub reverse: bool,
    /// Hidden (`SGR 8`): the text is in the cell, and a terminal does not show it. Some programs
    /// do that with a password.
    ///
    /// So check it for a password field. [`Screen::text`] has the hidden text as well, so it looks
    /// the same whether the program hides the password or not.
    #[doc(alias("password", "hidden", "invisible", "secret", "masked"))]
    pub conceal: bool,
    /// Crossed out (`SGR 9`).
    #[doc(alias = "crossed out")]
    pub strikethrough: bool,
}

/// Which events of the mouse the program wants. [`Screen::mouse_mode`] returns it.
///
/// [`Terminal::click`](crate::Terminal::click) and the other methods for the mouse look at it
/// themselves.
#[doc(alias("mouse tracking", "mouse capture"))]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum MouseMode {
    /// No mouse tracking enabled.
    #[default]
    None,
    /// X10 mode (`CSI ?9 h`): presses only.
    Press,
    /// VT200 mode (`CSI ?1000 h`): presses and releases.
    PressRelease,
    /// Button-event tracking (`CSI ?1002 h`): presses, releases, and motion
    /// while a button is held down.
    ButtonMotion,
    /// Any-event tracking (`CSI ?1003 h`): presses, releases, and all
    /// motion.
    AnyMotion,
}

impl MouseMode {
    /// The bit this mode occupies in a [`MouseModes`] set; `None` has none.
    fn bit(self) -> u8 {
        match self {
            MouseMode::None => 0,
            MouseMode::Press => 1,
            MouseMode::PressRelease => 2,
            MouseMode::ButtonMotion => 4,
            MouseMode::AnyMotion => 8,
        }
    }

    /// Every tracking mode, in the order of the private modes that enable
    /// them: `?9`, `?1000`, `?1002`, `?1003`.
    const TRACKING: [MouseMode; 4] = [
        MouseMode::Press,
        MouseMode::PressRelease,
        MouseMode::ButtonMotion,
        MouseMode::AnyMotion,
    ];
}

/// All mouse modes that the program has switched on. [`Screen::mouse_modes`] returns them.
///
/// ```no_run
/// # fn main() -> termlens::Result<()> {
/// # let mut t = termlens::Terminal::builder().spawn("true")?;
/// use termlens::MouseMode;
///
/// t.wait_until(|s| s.mouse_modes().contains(MouseMode::AnyMotion))?;
/// # Ok(())
/// # }
/// ```
///
/// A terminal works in one mode at a time, the last one, which is [`Screen::mouse_mode`]. But a
/// program can ask for several: crossterm's `EnableMouseCapture` asks for three. With this set
/// a test notices when one of them is missing.
///
/// Switching off one mode switches off all, as in xterm, and empties the set.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
// `Deserialize` is written by hand in `serde_impl.rs`, to drop the bits no
// mode occupies (#582).
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MouseModes(u8);

impl MouseModes {
    /// The set holding the modes whose bits are set in `bits`. A bit no mode
    /// occupies is dropped: kept, it counted in `len()` and never appeared
    /// in `iter()`, and a saved screen can carry one (#582).
    pub(crate) fn from_bits(bits: u8) -> Self {
        let known = MouseMode::TRACKING
            .iter()
            .fold(0, |known, mode| known | mode.bit());
        Self(bits & known)
    }

    /// Whether the application currently has `mode` enabled.
    ///
    /// [`MouseMode::None`] is not a tracking mode; asking for it answers
    /// whether the set is empty, so `contains(MouseMode::None)` reads as
    /// "the application asked for no tracking at all".
    #[must_use]
    pub fn contains(self, mode: MouseMode) -> bool {
        match mode {
            MouseMode::None => self.is_empty(),
            tracking => self.0 & tracking.bit() != 0,
        }
    }

    /// True while no tracking mode is enabled.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// How many tracking modes are enabled.
    #[must_use]
    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// The enabled modes, in the order of the private modes that enable
    /// them (`?9`, `?1000`, `?1002`, `?1003`).
    pub fn iter(self) -> impl Iterator<Item = MouseMode> {
        MouseMode::TRACKING
            .into_iter()
            .filter(move |mode| self.0 & mode.bit() != 0)
    }
}

impl fmt::Debug for MouseModes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// The shape of the cursor that the program has asked for. [`Screen::cursor_shape`] returns
/// it, and [`Screen::cursor_blink`] says whether it blinks.
///
/// An editor often shows its mode this way. And a program should give the shape back when it
/// ends, which a test can check too. Most programs do that with `CSI 0 SP q`, in crossterm
/// `SetCursorStyle::DefaultUserShape`. It makes the cursor a blinking [`Block`](Self::Block), as
/// in xterm.
#[doc(alias("caret", "DECSCUSR"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum CursorShape {
    /// The program has not asked for a shape, or has reset the terminal since (`ESC c` or
    /// `CSI ! p`). Most terminals draw a block then.
    #[default]
    Default,
    /// A filled block — `DECSCUSR` 0 and 1 (blinking) or 2 (steady).
    Block,
    /// An underline — `DECSCUSR` 3 (blinking) or 4 (steady).
    Underline,
    /// A vertical bar — `DECSCUSR` 5 (blinking) or 6 (steady).
    Bar,
}

/// The [`cursor_style`](TermState::cursor_style) of a cursor mode 12 makes
/// blink while no `DECSCUSR` has named its shape. `DECSCUSR` pairs each
/// shape's blinking and steady cursor, 1 and 2, 3 and 4, 5 and 6, and takes
/// nothing above; this and [`DEFAULT_STEADY`] are one pair more, for the
/// default shape. A termlens before #933 reads either out of a JSON file as
/// a style it does not know: the default shape, and no word on blinking.
const DEFAULT_BLINKING: u8 = 7;
/// The same once mode 12 has stopped it.
const DEFAULT_STEADY: u8 = 8;

/// Whether the cursor of a [`cursor_style`](TermState::cursor_style)
/// blinks; `None` where the application has not said.
pub(crate) fn cursor_blinks(style: Option<u8>) -> Option<bool> {
    match style {
        Some(0 | 1 | 3 | 5 | DEFAULT_BLINKING) => Some(true),
        Some(2 | 4 | 6 | DEFAULT_STEADY) => Some(false),
        _ => None,
    }
}

/// `style` once mode 12 has started or stopped the cursor's blinking: the
/// same shape, and itself where it says as much already.
pub(crate) fn with_cursor_blink(style: Option<u8>, blinks: bool) -> Option<u8> {
    if cursor_blinks(style) == Some(blinks) {
        return style;
    }
    let (blinking, steady) = match style {
        Some(0..=2) => (1, 2),
        Some(3..=4) => (3, 4),
        Some(5..=6) => (5, 6),
        _ => (DEFAULT_BLINKING, DEFAULT_STEADY),
    };
    Some(if blinks { blinking } else { steady })
}

/// What the program has sent and termlens does not know. [`Screen::unsupported`] returns it,
/// and has [an example](Screen::unsupported).
///
/// Each sequence is listed once, in the form of the error messages: `^[` is the Esc character.
/// It can be compared with a list of texts, and it is a cheap copy.
#[derive(Clone, Copy)]
pub struct Unsupported<'a> {
    retained: &'a [Arc<str>],
    overflow: u64,
}

impl<'a> Unsupported<'a> {
    /// True when nothing unsupported was seen at all — no retained shape
    /// and no overflow.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.retained.is_empty() && self.overflow == 0
    }

    /// Distinct shapes retained (at most 32). Not the total: add
    /// [`overflow`](Self::overflow) for that.
    #[must_use]
    pub fn len(&self) -> usize {
        self.retained.len()
    }

    /// The retained shapes, first seen first.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &'a str> + 'a {
        self.retained.iter().map(|shape| &**shape)
    }

    /// Whether `sequence` — in the same form, e.g. `"^[[53m"` — is among the
    /// retained shapes. A shape past the retention bound is counted in
    /// [`overflow`](Self::overflow) and cannot be found here.
    #[must_use]
    pub fn contains(&self, sequence: &str) -> bool {
        self.retained.iter().any(|shape| &**shape == sequence)
    }

    /// Distinct shapes seen beyond the 32 retained, counted only. A shape
    /// counts once however often it is sent, for the first 256 such shapes;
    /// past those, a shape not among them counts each time it is sent.
    #[must_use]
    pub fn overflow(&self) -> u64 {
        self.overflow
    }
}

impl<'a> IntoIterator for Unsupported<'a> {
    type Item = &'a str;
    type IntoIter = UnsupportedIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        UnsupportedIter(self.retained.iter())
    }
}

/// The iterator over an [`Unsupported`] view's retained shapes.
#[derive(Debug, Clone)]
pub struct UnsupportedIter<'a>(std::slice::Iter<'a, Arc<str>>);

impl<'a> Iterator for UnsupportedIter<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        self.0.next().map(|shape| &**shape)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl ExactSizeIterator for UnsupportedIter<'_> {}

impl fmt::Debug for Unsupported<'_> {
    /// `["^[[53m"]`, or `["^[[53m", …] (+8 more)` when shapes overflowed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()?;
        if self.overflow > 0 {
            write!(f, " (+{} more)", self.overflow)?;
        }
        Ok(())
    }
}

impl PartialEq for Unsupported<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.overflow == other.overflow && self.iter().eq(other.iter())
    }
}

impl Eq for Unsupported<'_> {}

/// Equal to a slice of shapes when the retained shapes match in order and
/// nothing overflowed — so `assert_eq!(s.unsupported(), ["^[[53m"])` pins
/// the whole record, and an empty array pins "nothing unsupported".
impl PartialEq<[&str]> for Unsupported<'_> {
    fn eq(&self, other: &[&str]) -> bool {
        self.overflow == 0 && self.iter().eq(other.iter().copied())
    }
}

impl<const N: usize> PartialEq<[&str; N]> for Unsupported<'_> {
    fn eq(&self, other: &[&str; N]) -> bool {
        *self == other[..]
    }
}

impl PartialEq<&[&str]> for Unsupported<'_> {
    fn eq(&self, other: &&[&str]) -> bool {
        *self == **other
    }
}

/// What the program has copied to the clipboard (`OSC 52`). [`Screen::clipboard`] returns it,
/// and has [an example](Screen::clipboard).
///
/// A message such as "copied!" on the screen says that something was copied. This says what.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Clipboard {
    targets: Arc<str>,
    text: Option<Arc<str>>,
}

impl Clipboard {
    pub(crate) fn new(targets: &str, text: Option<String>) -> Self {
        Self {
            targets: Arc::from(targets),
            text: text.map(Arc::from),
        }
    }

    /// The copied text, or `None` when the payload was not usable text.
    ///
    /// `None` means the application sent something termlens could not
    /// decode: base64 with invalid characters or a broken length, bytes
    /// that are not valid UTF-8, or more than 64 KiB of base64, which
    /// [`Screen::unsupported`] lists as well. It is deliberately distinct
    /// from `Some("")`, which is a real write of nothing — the way an
    /// application clears the clipboard.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// The selections written to, exactly as the application named them:
    /// `c` (clipboard), `p` (primary), `q`, `s`, or `0`–`7`, in any
    /// combination — an application writing to the wrong one is a real bug
    /// worth catching.
    ///
    /// Empty means the application named none, in which case a real
    /// terminal picks its default (xterm: `s0`, which is the selection it
    /// is configured to use, and cut buffer 0).
    #[must_use]
    pub fn targets(&self) -> &str {
        &self.targets
    }
}

/// A link that the program has drawn (`OSC 8`). [`Screen::links`] returns them, and has
/// [an example](Screen::links).
///
/// On the screen a link looks like any other text. So without this a test does not notice that
/// a link is missing, or leads to the wrong place.
#[doc(alias("hyperlink", "url"))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Link {
    uri: Arc<str>,
    id: Option<Arc<str>>,
    label: Option<Arc<str>>,
    closed: bool,
}

impl Link {
    pub(crate) fn open(uri: &str, id: Option<&str>) -> Self {
        Self {
            uri: Arc::from(uri),
            id: id.map(Arc::from),
            label: None,
            closed: false,
        }
    }

    pub(crate) fn close(&mut self, label: Option<String>) {
        self.label = label.map(Arc::from);
        self.closed = true;
    }

    /// Returns the address that the link leads to, as the program wrote it. A byte that is no valid
    /// UTF-8 is a U+FFFD here, so such an address equals none that a test expects.
    #[must_use]
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Returns the `id=` of the link, if the program gave one. The parts of a link that goes on in
    /// another row have the same, so a terminal knows that they belong together, and so does a test.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Returns the text of the link, which a user sees and clicks.
    ///
    /// It is `None` while the link is open, see [`closed`](Self::closed), and if the program wrote
    /// more into it than termlens keeps. `Some("")` is a link without any text. Line breaks and
    /// other control characters are left out.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Says whether the link has ended: by `OSC 8 ; ; ST`, by the next link, or by a reset of the
    /// terminal.
    ///
    /// `false` is worth a check. In a real terminal every character that is written after an open
    /// link belongs to it, so half the screen can be clicked and leads to the wrong place.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closed
    }
}

/// Out-of-band terminal state captured with each snapshot. Deliberately
/// invisible in the text rendering (existing snapshot files stay valid);
/// exposed through the accessors on [`Screen`].
///
/// Held behind a single [`Arc`] on [`Screen`], for two reasons that pull the
/// same way. `Screen` is embedded in every [`Error`](crate::Error), so its
/// size is load-bearing — enough scalars here and `Result<T>` grows past
/// what clippy's `result_large_err` will accept. And a `Screen` clone then
/// bumps one refcount instead of copying every field, which matters because
/// a clone happens on each wait evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
// `Serialize` is written out in `serde_impl.rs`.
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub(crate) struct TermState {
    pub(crate) title: Arc<str>,
    pub(crate) alternate_screen: bool,
    pub(crate) bracketed_paste: bool,
    pub(crate) application_cursor: bool,
    /// The one protocol the terminal reports in — the tracking mode set
    /// last, and none once any of them is reset (#693) — which is also
    /// what `click` and `scroll` encode for.
    pub(crate) mouse: MouseMode,
    /// The tracking modes the application has asked for and not yet
    /// released, kept by the sequence tracker (#151).
    pub(crate) mouse_modes: MouseModes,
    /// Behind an `Arc` deliberately: `Screen` is embedded in every
    /// `Error` and cloned on every wait, so its size is load-bearing.
    pub(crate) clipboard: Option<Arc<Clipboard>>,
    /// Bells rung in ground state (a `BEL` terminating an OSC string is a
    /// terminator, not a bell).
    pub(crate) bells: u64,
    /// Whether the application enabled focus reporting (mode 1004).
    pub(crate) focus_events: bool,
    /// The cursor the application asked for; `None` until it asks. The raw
    /// `DECSCUSR` parameter, 0 to 6, rather than a shape and a blink flag,
    /// because the parameter is what the application actually said; the
    /// other of a shape's two once mode 12 has started or stopped its
    /// blinking; and [`DEFAULT_BLINKING`] or [`DEFAULT_STEADY`] where the
    /// application has sent that mode alone.
    pub(crate) cursor_style: Option<u8>,
    /// `OSC 8` hyperlinks emitted, oldest first, behind an `Arc` so a
    /// snapshot costs one refcount rather than a copy of every link.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "serde_impl::links"))]
    pub(crate) links: Arc<Vec<Link>>,
    /// Inline graphics payloads transmitted.
    pub(crate) graphics: GraphicsSeen,
    /// Completed synchronized updates. Filled in by the terminal rather
    /// than the emulator, which does not own the frame count.
    pub(crate) repaints: u64,
    /// Rows that have scrolled off the top, oldest first, as text.
    ///
    /// Text rather than cells, deliberately: a thousand rows of styled
    /// cells per snapshot would dominate the cost of every wait, and
    /// history is asserted on for its content. Shared with the emulator and
    /// every other snapshot taken since the history last changed, and in
    /// chunks with the ones before that (#856).
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "serde_impl::history_text")
    )]
    pub(crate) scrollback: HistoryRows<Arc<str>>,
    /// The scrolled-off rows as cells, when the terminal retains styled
    /// history; `None` when it does not. In lockstep with `scrollback`.
    // `default` keeps what the derive did for a missing `Option` field,
    // which a `deserialize_with` would otherwise make an error.
    #[cfg_attr(
        feature = "serde",
        serde(default, deserialize_with = "serde_impl::history_cells")
    )]
    pub(crate) scrollback_cells: Option<HistoryRows<Arc<[Cell]>>>,
    /// Per row, whether it ended in a soft wrap rather than a line end —
    /// the backend's own record, never asked for before #265.
    pub(crate) wrapped: Arc<[bool]>,
    /// `IRM` is set: the application left the terminal in insert mode.
    pub(crate) insert_mode: bool,
    /// `DECAWM` is set, as it is at the start. The JSON says so only where
    /// it is not.
    #[cfg_attr(feature = "serde", serde(default = "serde_impl::line_wrap"))]
    pub(crate) line_wrap: bool,
    /// Escape sequences nobody honoured, distinct, first seen first (#266).
    #[cfg_attr(feature = "serde", serde(deserialize_with = "serde_impl::unsupported"))]
    pub(crate) unsupported: Arc<[Arc<str>]>,
    /// Distinct unsupported shapes beyond the bound, counted only.
    pub(crate) unsupported_overflow: u64,
    /// `ESC g` seen: a flash rather than a beep.
    pub(crate) visual_bells: u64,
}

impl Default for TermState {
    fn default() -> Self {
        Self {
            title: Arc::from(""),
            alternate_screen: false,
            bracketed_paste: false,
            application_cursor: false,
            mouse: MouseMode::None,
            mouse_modes: MouseModes::default(),
            clipboard: None,
            bells: 0,
            focus_events: false,
            cursor_style: None,
            links: Arc::new(Vec::new()),
            graphics: GraphicsSeen::default(),
            repaints: 0,
            scrollback: HistoryRows::default(),
            scrollback_cells: None,
            wrapped: Arc::from([] as [bool; 0]),
            insert_mode: false,
            line_wrap: true,
            unsupported: Arc::from([] as [Arc<str>; 0]),
            unsupported_overflow: 0,
            visual_bells: 0,
        }
    }
}

/// One cell of the screen: a character and its style. [`Screen::cell`] returns one, and has
/// [an example](Screen::cell).
#[derive(Debug, Clone, PartialEq, Eq)]
// As for `Style`.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Cell {
    // Nearly always lent (`lent`): a snapshot has one for every cell.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "serde_impl::contents"))]
    contents: Cow<'static, str>,
    style: Style,
    wide: bool,
    wide_continuation: bool,
}

impl Cell {
    pub(crate) fn new(contents: String, style: Style, wide: bool, wide_continuation: bool) -> Self {
        Self::with_text(Cow::Owned(contents), style, wide, wide_continuation)
    }

    pub(crate) fn with_text(
        contents: Cow<'static, str>,
        style: Style,
        wide: bool,
        wide_continuation: bool,
    ) -> Self {
        Self {
            contents,
            style,
            wide,
            wide_continuation,
        }
    }

    /// The character in the cell, with its accents. An empty cell and the second half of a wide
    /// character have an empty text.
    #[must_use]
    pub fn contents(&self) -> &str {
        &self.contents
    }

    /// How the cell is drawn.
    #[must_use]
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// Says whether the character takes two columns, as Chinese, Japanese and Korean characters
    /// and most emoji do. The next cell is then its second half.
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.wide
    }

    /// Says whether the cell is the second half of a wide character.
    #[must_use]
    pub fn is_wide_continuation(&self) -> bool {
        self.wide_continuation
    }
}

/// Whether two cursors look the same on screen.
///
/// A hidden cursor draws nothing, so *where* it sits is not part of the
/// picture — and the snapshot text format does not record it, which is what
/// made a parsed snapshot report a difference against its own original that
/// no one could see (#298). A visible cursor's position is part of the
/// picture, and so is the visibility itself.
pub(crate) fn same_cursor(a: (u16, u16, bool), b: (u16, u16, bool)) -> bool {
    match (a.2, b.2) {
        (false, false) => true,
        (true, true) => (a.0, a.1) == (b.0, b.1),
        _ => false,
    }
}

/// Where [`Screen::locate`] has found a text. It has [an example](Screen::locate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Location {
    /// On the visible grid, at this `(row, col)` — the same coordinates
    /// [`Screen::find`] reports.
    Screen {
        /// Grid row, zero-based from the top.
        row: u16,
        /// Grid column, zero-based, a real terminal column.
        col: u16,
    },
    /// In the retained history, in row `row` counting from the oldest
    /// retained row, at display column `col` of that row as it was
    /// captured. Not a grid coordinate, and not stable across a resize.
    History {
        /// History row, oldest first.
        row: usize,
        /// Display column within that row, as captured.
        col: u16,
    },
}

impl Location {
    /// True when the needle is on the visible grid.
    ///
    /// ```text
    /// assert!(s.locate("total").is_some_and(Location::is_on_screen));
    /// ```
    #[must_use]
    pub fn is_on_screen(self) -> bool {
        matches!(self, Location::Screen { .. })
    }

    /// True when the needle has scrolled off into the retained history.
    #[must_use]
    pub fn is_in_history(self) -> bool {
        matches!(self, Location::History { .. })
    }

    /// The column, in either region: a real terminal column on the grid,
    /// the display column of the row *as it was captured* in history.
    /// Both are zero-based and both answer "how far along the row".
    ///
    /// There is deliberately no `row()`. The two rows are different
    /// things — a grid row counted from the top of the screen, a history
    /// row counted from the oldest retained line — and one accessor
    /// returning either would invite exactly the confusion this enum
    /// exists to prevent. Match on the variant when the row matters.
    #[must_use]
    pub fn col(self) -> u16 {
        match self {
            Location::Screen { col, .. } | Location::History { col, .. } => col,
        }
    }
}

/// One stretch of a row whose cells all satisfy a predicate, as long as it
/// goes: what [`Screen::runs_where`] returns, one per stretch.
///
/// `#[non_exhaustive]`, so it is read rather than built — `run.row`,
/// `run.cols`, `run.text` — and a field added later breaks nobody.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Run {
    /// Grid row, zero-based from the top.
    pub row: u16,
    /// The real terminal columns the run covers, end exclusive. A wide
    /// character is in or out of a run whole, so it covers both of its
    /// columns.
    pub cols: Range<u16>,
    /// The text of those cells as [`Screen::rect_text`] reads them: the
    /// characters the application sent, unfolded, a blank cell as a space,
    /// trailing whitespace stripped. A run of blank cells reads as `""`,
    /// and `cols` still says where it is.
    pub text: String,
}

/// An immutable snapshot of the terminal screen.
///
/// Cheap to clone (the grid is shared behind an [`Arc`]); every clone
/// observes the same instant. Cheap to keep as well: two screens share each
/// row that nothing was written to between them.
///
/// Coordinates are `(row, col)`, zero-based, with `(0, 0)` at the top left.
/// [`Screen::size`] follows the terminal convention of *columns × rows*
/// instead — the same order as
/// [`TerminalBuilder::size`](crate::TerminalBuilder::size).
///
/// The [`Display`](fmt::Display) rendering is the text format of a
/// [saved screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md):
/// a header line, then the grid with trailing
/// whitespace stripped per line. Trailing blanks are *preserved* inside the
/// grid itself, so coordinate queries like [`Screen::cell`] and
/// [`Screen::find`] are unaffected by the trimming.
///
/// # Equality
///
/// `==` means **the same observation**: every cell, the cursor, the size,
/// and all the out-of-band state — title, modes, clipboard, links,
/// graphics, retained history, and the cumulative
/// [`repaints`](Self::repaints) and [`bells`](Self::bells) counters — agree.
/// That is deliberately stricter than "looks the same": two visually
/// identical snapshots taken either side of a bell compare unequal, because
/// they *are* different moments, and a test asking "did anything change?"
/// usually wants to hear about the bell. For "looks the same", compare
/// [`with_styles`](Self::with_styles) renderings, which cover text and
/// style and nothing invisible. Comparing plain `to_string()` output is the
/// trap to avoid: [`Display`](fmt::Display) is text only, so two screens
/// that differ only in a highlight, a colour or a concealed field compare
/// equal that way.
#[derive(Clone, PartialEq, Eq)]
pub struct Screen {
    cols: u16,
    rows: u16,
    cursor_row: u16,
    cursor_col: u16,
    cursor_visible: bool,
    /// The cells, a row at a time, each shared with every other screen that
    /// has it unchanged.
    cells: Arc<[Arc<Row>]>,
    state: Arc<TermState>,
}

/// # Find a text
///
/// These look at the visible screen. For rows that have left it at the top, see
/// [below](#what-has-scrolled-away).
impl Screen {
    /// Says whether a text is on the screen.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x2  cursor: 0,0\nHello, Ada\n2 new messages")?;
    /// assert!(s.contains("Hello, Ada"));
    /// assert!(s.contains("Ada\n2 new"));  // over two rows
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A text is not found when it
    ///
    /// - **has left the screen at the top.** Ask [`full_text`](Self::full_text) then. A
    ///   wait that fails says how many rows have gone;
    /// - **is wrapped** at the right edge, because there it is two rows. Ask
    ///   [`logical_text`](Self::logical_text) then;
    /// - **ends with spaces.** Spaces at the end of a row are not part of its text.
    ///
    /// # Which characters are the same
    ///
    /// What looks the same is the same. An `é` is found whether the program writes it as
    /// one code point or as an `e` and an accent, and `⚠` is found with or without the
    /// selector for its colourful form. But an `e` is not found where the screen shows `é`:
    /// only whole characters match.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # use termlens::Screen;
    /// let s = Screen::parse("size: 20x1  cursor: 0,0\ncafe\u{301} ⚠\u{fe0f} Low")?;
    /// assert!(s.contains("caf\u{e9}"));
    /// assert!(s.contains("⚠ Low"));
    /// assert!(!s.contains("cafe"));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// To compare the exact code points that the program wrote, use the text itself, for
    /// example `s.text().contains(…)`.
    #[doc(alias("has", "includes", "assert", "see", "shows"))]
    #[must_use]
    pub fn contains(&self, needle: &str) -> bool {
        self.find(needle).is_some()
    }

    /// Says where a text is: its row, then its column, both from 0.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x2  cursor: 0,0\nHello\n  [ Save ]")?;
    /// assert_eq!(s.find("Save"), Some((1, 4)));
    /// assert_eq!(s.find("Cancel"), None);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// If the text is there more than once, this is the first one, from top to bottom and
    /// left to right. [`contains`](Self::contains) says which text matches.
    ///
    /// **For a click the order is the other way round:**
    /// [`Terminal::click`](crate::Terminal::click) takes the column first. So take the pair
    /// apart:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let (row, col) = t.screen().find("Save").expect("the button is there");
    /// t.click(col, row)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A Chinese, Japanese or Korean character takes two columns, and so do most emoji. The
    /// column counts them so.
    #[doc(alias("position", "search", "locate", "where", "index"))]
    #[must_use]
    pub fn find(&self, needle: &str) -> Option<(u16, u16)> {
        let mut first = None;
        self.for_each_match(
            needle,
            |_, _| true,
            |at, _| {
                first = Some(at);
                false
            },
        );
        first
    }

    /// Says where a text is, every time it is there.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x3  cursor: 0,0\nitem\nitem\nitem")?;
    /// assert_eq!(s.find_all("item"), [(0, 0), (1, 0), (2, 0)]);
    /// assert_eq!(s.find_all("item").len(), 3);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Two places never overlap: in `aaaa` there are two times `aa`.
    /// [`contains`](Self::contains) says which text matches.
    #[doc(alias("count", "occurrences"))]
    #[must_use]
    pub fn find_all(&self, needle: &str) -> Vec<(u16, u16)> {
        let mut all = Vec::new();
        self.for_each_match(
            needle,
            |_, _| true,
            |at, _| {
                all.push(at);
                true
            },
        );
        all
    }

    /// Says whether a row matches a regular expression.
    ///
    /// ```
    /// # #[cfg(feature = "regex")]
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,0\nmyapp 1.42.0 ready")?;
    /// let version = regex::Regex::new(r"\d+\.\d+\.\d+").unwrap();
    /// assert!(s.matches(&version));
    /// # Ok(())
    /// # }
    /// # #[cfg(not(feature = "regex"))]
    /// # fn main() {}
    /// ```
    ///
    /// Each row is looked at on its own, without the spaces at its end. So `^` and `$` are
    /// the begin and the end of a row.
    #[doc(alias("regex", "pattern"))]
    #[cfg(feature = "regex")]
    #[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
    #[must_use]
    pub fn matches(&self, re: &regex::Regex) -> bool {
        self.find_match(re).is_some()
    }

    /// Finds the first text that matches a regular expression: its row, its column and the
    /// text.
    ///
    /// ```
    /// # #[cfg(feature = "regex")]
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,0\nmyapp 1.42.0 ready")?;
    /// let version = regex::Regex::new(r"\d+\.\d+\.\d+").unwrap();
    /// let (row, col, text) = s.find_match(&version).expect("a version");
    /// assert_eq!((row, col, text.as_str()), (0, 6, "1.42.0"));
    /// # Ok(())
    /// # }
    /// # #[cfg(not(feature = "regex"))]
    /// # fn main() {}
    /// ```
    #[doc(alias("regex", "pattern", "extract", "capture"))]
    #[cfg(feature = "regex")]
    #[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
    #[must_use]
    pub fn find_match(&self, re: &regex::Regex) -> Option<(u16, u16, String)> {
        let mut first = None;
        self.for_each_regex_match(re, |m| {
            first = Some(m);
            false
        });
        first
    }

    /// Finds all texts that match a regular expression, each with its row and its column.
    /// [`find_match`](Self::find_match) has [an example](Self::find_match).
    #[doc(alias("regex", "pattern"))]
    #[cfg(feature = "regex")]
    #[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
    #[must_use]
    pub fn find_all_matches(&self, re: &regex::Regex) -> Vec<(u16, u16, String)> {
        let mut all = Vec::new();
        self.for_each_regex_match(re, |m| {
            all.push(m);
            true
        });
        all
    }
}

/// # Read the text
impl Screen {
    /// Returns the whole screen as text, one line for each row.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x2  cursor: 0,0\nName: Ada\nAge:  36")?;
    /// assert_eq!(s.text(), "Name: Ada\nAge:  36");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Spaces at the end of a row are left out, and empty rows are there as empty lines.
    #[doc(alias("contents", "string", "to_string", "output"))]
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (at, row) in self.cells.iter().enumerate() {
            if at > 0 {
                out.push('\n');
            }
            row.push_trimmed(&mut out);
        }
        out
    }

    /// Returns the text of one row, with the spaces at its end.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 12x2  cursor: 0,0\nName: Ada\nAge:  36")?;
    /// assert_eq!(s.row_text(1), "Age:  36    ");
    /// assert_eq!(s.row_text(s.rows() - 1).trim_end(), "Age:  36"); // the last row
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Panics
    ///
    /// If there is no such row.
    #[doc(alias("line", "row"))]
    #[must_use]
    #[track_caller]
    pub fn row_text(&self, row: u16) -> String {
        assert!(
            row < self.rows,
            "row_text: row {row} is outside the {}-row screen",
            self.rows
        );
        let mut out = String::with_capacity(usize::from(self.cols));
        self.cells[usize::from(row)].push_text(&mut out);
        out
    }

    /// Returns the text of a part of the screen: first the columns, then the rows.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x2  cursor: 0,0\nfiles   | preview\nmain.rs | fn main()")?;
    /// assert_eq!(s.rect_text(10.., ..), "preview\nfn main()"); // the right half
    /// assert_eq!(s.rect_text(..7, 1..2), "main.rs");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A range may go over the edge; it then ends there. A wide character belongs to the
    /// part that has its first column.
    ///
    /// # Panics
    ///
    /// If a range runs backwards, such as `3..0`. Mostly columns and rows were swapped
    /// then.
    #[doc(alias("pane", "region", "column", "area", "window"))]
    #[must_use]
    #[track_caller]
    pub fn rect_text(&self, cols: impl RangeBounds<u16>, rows: impl RangeBounds<u16>) -> String {
        let (col_start, col_end) = clamp_range(&cols, self.cols, "column", "rect_text");
        let (row_start, row_end) = clamp_range(&rows, self.rows, "row", "rect_text");
        let mut out = String::new();
        for row in row_start..row_end {
            if row > row_start {
                out.push('\n');
            }
            let mut line = String::new();
            for col in col_start..col_end {
                let Some(cell) = self.cell(row, col) else {
                    break;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                if cell.contents().is_empty() {
                    line.push(' ');
                } else {
                    line.push_str(cell.contents());
                }
            }
            out.push_str(line.trim_end());
        }
        out
    }

    /// Returns the text with long lines joined again, which the terminal had wrapped at the
    /// right edge.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// let mut t = termlens::Terminal::builder()
    ///     .size(20, 4)
    ///     .args(["-c", "echo 'the quick brown fox jumps'; read line"])
    ///     .spawn("sh")?;
    /// let s = t.wait_until(|s| s.contains("jumps"))?;
    /// assert!(!s.contains("fox jumps")); // it is on two rows
    /// assert!(s.logical_text().contains("fox jumps"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Only lines that the terminal wrapped are joined. Most full-screen programs wrap their
    /// text themselves, and there is no way to see that. And two rows stay joined when a
    /// program only draws other text over them, without erasing them first.
    #[doc(alias("wrap", "unwrap", "reflow", "long line"))]
    #[must_use]
    pub fn logical_text(&self) -> String {
        let mut out = String::new();
        // Where the line begins that is being put together at the end of it.
        let mut line = 0;
        for (row, cells) in (0..self.rows).zip(self.cells.iter()) {
            let last = row + 1 == self.rows;
            // The last row can say that it goes on too, and nothing is below.
            if self.row_wrapped(row) && !last {
                cells.push_drawn(&mut out);
                continue;
            }
            cells.push_trimmed(&mut out);
            out.truncate(line + out[line..].trim_end().len());
            if !last {
                out.push('\n');
            }
            line = out.len();
        }
        out
    }

    /// Says whether the line in a row goes on in the next one, because the terminal wrapped
    /// it. [`logical_text`](Self::logical_text) has [an example](Self::logical_text) of such
    /// a line.
    ///
    /// For a row that does not exist it is `false`. The line ends in this row when the program
    /// deletes something in it or erases it to the right. Text that is drawn over the row
    /// changes nothing.
    #[doc(alias = "wrap")]
    #[must_use]
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.state
            .wrapped
            .get(usize::from(row))
            .copied()
            .unwrap_or(false)
    }
}

/// # Look at colours and styles
impl Screen {
    /// Finds a text that is drawn in a certain way, such as the selected entry of a list.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// use termlens::{Color, Screen};
    ///
    /// // `beta` is selected on the left, and once more, in cyan, on the right.
    /// let s = Screen::parse(
    ///     "size: 20x2  cursor: 0,0\n  alpha\n> beta    beta\n\nstyles:\n1: 0-5 reverse; 10-13 fg=6",
    /// )?;
    /// assert_eq!(s.find_all("beta"), [(1, 2), (1, 10)]);
    /// assert_eq!(s.find_all_styled("beta", |c| c.style().reverse), [(1, 2)]);
    /// assert_eq!(s.find_all_styled("beta", |c| c.style().fg == Color::Indexed(6)), [(1, 10)]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Every character of the text must fit. A text that is bold only in its first half is
    /// not found by `|c| c.style().bold`. [`Style`] has the list of what can be asked.
    #[doc(alias("highlight", "selected", "selection", "colour", "color"))]
    #[must_use]
    pub fn find_all_styled(&self, needle: &str, style: impl Fn(&Cell) -> bool) -> Vec<(u16, u16)> {
        let mut all = Vec::new();
        // Each row's verdicts are worked out once, and only for a row a
        // match touches: a needle found nowhere costs no call of `style`.
        let mut verdicts: Vec<Option<Vec<bool>>> = vec![None; usize::from(self.rows)];
        self.for_each_match(
            needle,
            |row, col| {
                verdicts[usize::from(row)]
                    .get_or_insert_with(|| self.cells_where(row, &style))
                    .get(usize::from(col))
                    .is_some_and(|&taken| taken)
            },
            |at, _| {
                all.push(at);
                true
            },
        );
        all
    }

    /// Finds all stretches that are drawn in a certain way, with their text.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # use termlens::Screen;
    /// # let s = Screen::parse("size: 12x3  cursor: 0,0\n  alpha\n> beta\n  gamma\n\nstyles:\n1: 0-11 reverse")?;
    /// let selected = s.runs_where(|c| c.style().reverse);
    /// assert_eq!(selected.len(), 1);          // one row is selected
    /// assert_eq!(selected[0].row, 1);
    /// assert_eq!(selected[0].text, "> beta");
    /// assert_eq!(selected[0].cols, 0..12);    // and it is marked from edge to edge
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Good for a question without a text: which row is selected? A stretch never goes over
    /// the end of a row.
    #[doc(alias("highlight", "selected", "selection", "span"))]
    #[must_use]
    pub fn runs_where(&self, style: impl Fn(&Cell) -> bool) -> Vec<Run> {
        let mut runs = Vec::new();
        for row in 0..self.rows {
            let taken = self.cells_where(row, &style);
            let mut col = 0;
            while col < self.cols {
                if !taken[usize::from(col)] {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < self.cols && taken[usize::from(col)] {
                    col += 1;
                }
                runs.push(Run {
                    row,
                    cols: start..col,
                    text: self.rect_text(start..col, row..=row),
                });
            }
        }
        runs
    }

    /// Finds the first cell that fits a condition: its row, then its column.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 12x2  cursor: 0,0\na choice\n\nstyles:\n0: 2-7 reverse")?;
    /// assert_eq!(s.find_by(|c| c.style().reverse), Some((0, 2)));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Empty cells are asked about too, since they can have a colour.
    #[doc(alias("highlight", "selected", "selection", "first cell"))]
    #[must_use]
    pub fn find_by(&self, mut predicate: impl FnMut(&Cell) -> bool) -> Option<(u16, u16)> {
        for row in 0..self.rows {
            for col in 0..self.cols {
                if predicate(self.cell(row, col)?) {
                    return Some((row, col));
                }
            }
        }
        None
    }

    /// Returns one cell, with its character and its style: first the row, then the column.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// use termlens::{Color, Screen};
    ///
    /// # let s = Screen::parse("size: 12x1  cursor: 0,0\nError: full\n\nstyles:\n0: 0-5 fg=1 bold")?;
    /// let (row, col) = s.find("Error").expect("an error");
    /// let cell = s.cell(row, col).expect("inside the screen");
    /// assert_eq!(cell.contents(), "E");
    /// assert_eq!(cell.style().fg, Color::Indexed(1)); // red
    /// assert!(cell.style().bold);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Outside the screen there is `None`.
    #[doc(alias("style", "colour", "color", "attribute", "character", "at"))]
    #[must_use]
    pub fn cell(&self, row: u16, col: u16) -> Option<&Cell> {
        self.cells.get(usize::from(row))?.get(usize::from(col))
    }
}

/// # Compare, mask, save
impl Screen {
    /// Writes the screen with its colours and attributes, for a snapshot that notices them
    /// too.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 12x1  cursor: 0,0\nError: full\n\nstyles:\n0: 0-5 fg=1 bold")?;
    /// assert_eq!(
    ///     s.with_styles().to_string(),
    ///     "size: 12x1  cursor: 0,0\nError: full\n\nstyles:\n0: 0-5 fg=1 bold"
    /// );
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// With insta it is `insta::assert_snapshot!(s.with_styles())`. A plain snapshot has the
    /// text alone, so it does not notice when the highlight moves to another row. The
    /// [format of a saved
    /// screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md)
    /// explains each line.
    #[doc(alias("snapshot", "colours", "colors"))]
    #[must_use]
    pub fn with_styles(&self) -> ScreenWithStyles<'_> {
        ScreenWithStyles { screen: self }
    }

    /// Replaces a text that is different in every run, such as a time or a path. The result
    /// is a screen again.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,0\nBuild 12:34:56 ok")?;
    /// let masked = s.mask_matching("12:34:56", '#');
    /// assert_eq!(masked.text(), "Build ######## ok");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Each column gets one `fill`, so nothing moves. The colours and the cursor stay as they
    /// are. A filter on the finished text, as insta has it, would move the rest of the row.
    ///
    /// With the `regex` feature, `mask_matches` takes a pattern such as
    /// `\d\d:\d\d:\d\d`.
    ///
    /// # Panics
    ///
    /// If `fill` is not one column wide.
    #[doc(alias("redact", "hide", "clock", "time", "date", "filter", "replace"))]
    #[must_use]
    #[track_caller]
    pub fn mask_matching(&self, pattern: &str, fill: char) -> Screen {
        // The matches are `find_all`'s: a scan of its own once masked
        // nothing of a needle that spans rows, which `find_all` reported
        // (#300).
        let width = usize::from(self.cols);
        let mut hits = vec![false; width * self.cells.len()];
        self.for_each_match(
            pattern,
            |_, _| true,
            |_, cells| {
                for &(row, cols) in cells {
                    for &col in cols {
                        hits[usize::from(row) * width + usize::from(col)] = true;
                    }
                }
                true
            },
        );
        self.apply_mask(hits, Some(fill))
    }

    /// Replaces everything that matches a regular expression, such as every time of day.
    ///
    /// ```
    /// # #[cfg(feature = "regex")]
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,0\nBuild 12:34:56 ok")?;
    /// let time = regex::Regex::new(r"\d\d:\d\d:\d\d").unwrap();
    /// assert_eq!(s.mask_matches(&time, '#').text(), "Build ######## ok");
    /// # Ok(())
    /// # }
    /// # #[cfg(not(feature = "regex"))]
    /// # fn main() {}
    /// ```
    ///
    /// [`mask_matching`](Self::mask_matching) does the same for a fixed text, and says what
    /// stays as it is.
    ///
    /// # Panics
    ///
    /// If `fill` is not one column wide.
    #[doc(alias("regex", "redact", "hide", "clock", "time", "date", "pattern"))]
    #[cfg(feature = "regex")]
    #[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
    #[must_use]
    #[track_caller]
    pub fn mask_matches(&self, re: &regex::Regex, fill: char) -> Screen {
        let re = nfc_regex(re);
        let width = usize::from(self.cols);
        let mut hits = vec![false; width * self.cells.len()];
        for (row, hits) in self.cells.iter().zip(hits.chunks_mut(width)) {
            let line = row.pattern_line();
            for m in re.find_iter(line.text()) {
                for &col in line.cols(m.start()..m.end()) {
                    hits[usize::from(col)] = true;
                }
            }
        }
        self.apply_mask(hits, Some(fill))
    }

    /// Empties a part of the screen that is different in every run: first the columns, then
    /// the rows.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x2  cursor: 0,0\nmyapp       CPU 93%\nready")?;
    /// assert_eq!(s.mask_rect(12.., 0..1).text(), "myapp\nready");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The colours and the cursor stay. Ranges work as in [`rect_text`](Self::rect_text), but a
    /// wide character at the edge is emptied as a whole, also if only its second column is in
    /// the range.
    ///
    /// # Panics
    ///
    /// If a range runs backwards.
    #[doc(alias("redact", "hide", "region", "area"))]
    #[must_use]
    #[track_caller]
    pub fn mask_rect(&self, cols: impl RangeBounds<u16>, rows: impl RangeBounds<u16>) -> Screen {
        let (col_start, col_end) = clamp_range(&cols, self.cols, "column", "mask_rect");
        let (row_start, row_end) = clamp_range(&rows, self.rows, "row", "mask_rect");
        self.masked(
            |row, col, _| {
                (row_start..row_end).contains(&row) && (col_start..col_end).contains(&col)
            },
            None,
        )
    }

    /// Empties every cell that fits a condition, such as everything that is drawn dim.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,0\nbuilt in 3.2 s\n\nstyles:\n0: 6-13 dim")?;
    /// assert_eq!(s.mask_cells(|c| c.style().dim).text(), "built");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The colours and the cursor stay.
    #[doc(alias("redact", "hide"))]
    #[must_use]
    pub fn mask_cells(&self, mut predicate: impl FnMut(&Cell) -> bool) -> Screen {
        self.masked(|_, _, cell| predicate(cell), None)
    }

    /// Compares two screens, and prints the rows that differ.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # use termlens::Screen;
    /// # let before = Screen::parse("size: 12x1  cursor: 0,0\nCounter: 1")?;
    /// # let after = Screen::parse("size: 12x1  cursor: 0,0\nCounter: 2")?;
    /// let diff = before.diff(&after);
    /// assert!(!diff.is_empty());
    /// assert_eq!(diff.changed_rows().collect::<Vec<_>>(), [0]);
    /// println!("{diff}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It compares the picture: the size, the cursor and every cell with its style. A title
    /// or a bell is not part of it. `==` is stricter and compares those too.
    ///
    /// A cell that was cleared and one with a space in it do not differ, and neither do other
    /// kinds of blanks. To tell them apart, compare [`Cell::contents`]. The style of a cell
    /// counts, also where it is blank. And an `é` that is one character differs from an `e` with
    /// an accent behind it, though [`contains`](Self::contains) takes them for the same.
    ///
    /// If the sizes differ, the part that both have is compared, and the text says what was
    /// left out.
    #[doc(alias("compare", "equal", "changes"))]
    #[must_use]
    pub fn diff(&self, other: &Screen) -> ScreenDiff {
        diff::between(self, other)
    }

    /// Reads a saved screen back: the text that [`Display`](std::fmt::Display) and
    /// [`with_styles`](Self::with_styles) write.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// use termlens::Screen;
    ///
    /// let s = Screen::parse("size: 12x1  cursor: 0,0\nError: full\n\nstyles:\n0: 0-5 fg=1 bold")?;
    /// assert!(s.contains("Error"));
    /// assert!(s.cell(0, 0).unwrap().style().bold);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Use it to compare with a file, or to try a check without a program. The size, the
    /// text, the styles and the cursor come back. The title, the modes and the history are not
    /// in the file. The [format of a saved
    /// screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md) has the
    /// rules, also for files of older versions.
    ///
    /// # Errors
    ///
    /// [`Error::Parse`](crate::Error::Parse) with the number of the line, if the text is not in this format.
    #[doc(alias("read", "load", "from_str"))]
    pub fn parse(text: &str) -> crate::Result<Screen> {
        parse::screen(text)
    }

    /// Draws the screen as an SVG picture, for a README or a bug report.
    ///
    /// ```no_run
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.wait_until(|s| s.contains("Ready"))?;
    /// std::fs::write("screen.svg", s.to_svg())?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Hidden text is left out, as in a terminal. The font is that of the viewer, a
    /// fixed-width one, and the text is fitted to the cells. A picture can look a little
    /// different on another computer, so don't compare it in a test: compare the text.
    ///
    /// A blinking text blinks also for somebody who has switched off movement in their system.
    /// [`to_html`](Self::to_html) respects that.
    #[doc(alias("screenshot", "image", "picture", "export"))]
    #[must_use]
    pub fn to_svg(&self) -> String {
        render::svg(self)
    }

    /// Writes the screen as HTML with its colours, for a web page or the summary of a CI run.
    ///
    /// ```no_run
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.wait_until(|s| s.contains("Ready"))?;
    /// std::fs::write("screen.html", s.to_html())?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It is one `<pre>` element, without a `<body>` around it. Hidden text is left out. A
    /// blinking text stands still for somebody who has switched off movement in their system.
    #[doc(alias("screenshot", "export", "web"))]
    #[must_use]
    pub fn to_html(&self) -> String {
        render::html(self)
    }

    /// Writes the screen as text with colour codes, to show it in a terminal.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.wait_until(|s| s.contains("Ready"))?;
    /// println!("{}", s.to_ansi());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Hidden text is in it, with the code that hides it.
    #[doc(alias("escape sequences", "colours", "colors", "print"))]
    #[must_use]
    pub fn to_ansi(&self) -> String {
        render::ansi(self)
    }
}

/// # What has scrolled away
///
/// A terminal keeps rows that have left the screen at the top, 1000 unless
/// [`scrollback`](crate::TerminalBuilder::scrollback) says otherwise.
impl Screen {
    /// Returns the history and the screen as one text. Use it for a program that prints more
    /// than fits.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// let mut t = termlens::Terminal::builder()
    ///     .size(20, 3)
    ///     .args(["-c", "for i in 1 2 3 4 5; do echo \"step $i\"; done; read line"])
    ///     .spawn("sh")?;
    /// let s = t.wait_until(|s| s.full_text().contains("step 5"))?;
    /// assert!(!s.contains("step 1"));
    /// assert!(s.full_text().contains("step 1"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It is a plain text, so it is compared byte by byte, unlike
    /// [`contains`](Self::contains).
    #[doc(alias("history", "scrollback", "log", "all output"))]
    #[must_use]
    pub fn full_text(&self) -> String {
        let mut out = self.scrollback_text();
        // Ask for rows, not for text: one blank history row has empty text
        // and still needs its line break (#964).
        if self.scrollback_rows() != 0 {
            out.push('\n');
        }
        out.push_str(&self.text());
        out
    }

    /// Returns the history alone, the oldest row first. [`full_text`](Self::full_text) has
    /// [an example](Self::full_text), and the screen as well.
    ///
    /// A row keeps the width it had when it left the screen. The alternate screen, which
    /// full-screen programs use, has no history.
    #[doc(alias = "history")]
    #[must_use]
    pub fn scrollback_text(&self) -> String {
        let mut out = String::new();
        for (i, row) in self.state.scrollback.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(row);
        }
        out
    }

    /// Says how many rows are in the history.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .size(20, 3)
    /// #     .args(["-c", "for i in 1 2 3 4 5; do echo \"step $i\"; done; read line"])
    /// #     .spawn("sh")?;
    /// let s = t.wait_until(|s| s.contains("step 5"))?;
    /// assert_eq!(s.scrollback_rows(), 3); // steps 1 to 3
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// When the history is full, the oldest rows go, and the number stays the same.
    #[doc(alias = "history")]
    #[must_use]
    pub fn scrollback_rows(&self) -> usize {
        self.state.scrollback.len()
    }

    /// Finds a text on the screen or in the history, and says in which of them.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .size(20, 3)
    /// #     .args(["-c", "for i in 1 2 3 4 5; do echo \"step $i\"; done; read line"])
    /// #     .spawn("sh")?;
    /// use termlens::Location;
    ///
    /// let s = t.wait_until(|s| s.contains("step 5"))?;
    /// assert_eq!(s.locate("step 1"), Some(Location::History { row: 0, col: 0 }));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The screen is searched first, then the history from its oldest row. Row 0 of the
    /// history is the oldest one. A text over several rows is found on the screen only.
    #[doc(alias("find", "history", "where"))]
    #[must_use]
    pub fn locate(&self, needle: &str) -> Option<Location> {
        if let Some((row, col)) = self.find(needle) {
            return Some(Location::Screen { row, col });
        }
        let needle = search::literal(needle).filter(|needle| !needle.contains('\n'))?;
        let mut history = self.state.scrollback.iter().enumerate();
        history.find_map(|(row, line)| {
            let line = Line::of_history(line);
            let found = line.find(&needle, 0)?;
            let col = line.col(found.start)?;
            Some(Location::History { row, col })
        })
    }

    /// Returns a cell of the history, with its style. The terminal must have been built with
    /// [`scrollback_styles`](crate::TerminalBuilder::scrollback_styles), which has
    /// [an example](crate::TerminalBuilder::scrollback_styles). Without it there is always
    /// `None`.
    ///
    /// Row 0 is the oldest one.
    #[doc(alias = "history colours")]
    #[must_use]
    pub fn scrollback_cell(&self, row: usize, col: u16) -> Option<&Cell> {
        self.state
            .scrollback_cells
            .as_ref()?
            .get(row)?
            .get(usize::from(col))
    }

    /// Says whether the history has styles, that is, whether
    /// [`scrollback_cell`](Self::scrollback_cell) can answer. The
    /// [builder](crate::TerminalBuilder::scrollback_styles) decides that, and has
    /// [an example](crate::TerminalBuilder::scrollback_styles).
    #[must_use]
    pub fn styled_scrollback(&self) -> bool {
        self.state.scrollback_cells.is_some()
    }
}

/// # Size, cursor and modes
impl Screen {
    /// Returns the size: the columns, then the rows.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 80x24  cursor: 0,0")?;
    /// assert_eq!(s.size(), (80, 24));
    /// assert_eq!((s.cols(), s.rows()), (80, 24));
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias("width", "height", "geometry", "dimensions"))]
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// Returns the number of columns. [`size`](Self::size) has [an example](Self::size).
    #[doc(alias("width", "columns"))]
    #[must_use]
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Returns the number of rows. [`size`](Self::size) has [an example](Self::size).
    #[doc(alias("height", "lines"))]
    #[must_use]
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Returns the cursor: its row, its column, and whether it can be seen.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: 0,6\nName:")?;
    /// assert_eq!(s.cursor(), (0, 6, true)); // behind "Name: "
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias("caret", "position"))]
    #[must_use]
    pub fn cursor(&self) -> (u16, u16, bool) {
        (self.cursor_row, self.cursor_col, self.cursor_visible)
    }

    /// Says whether the cursor can be seen.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let s = termlens::Screen::parse("size: 20x1  cursor: hidden\n> alpha")?;
    /// assert!(!s.cursor_visible(), "a list hides the cursor");
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias("caret", "hidden cursor"))]
    #[must_use]
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// Returns the shape that the program has given the cursor.
    ///
    /// ```no_run
    /// # use termlens::{CursorShape, Key};
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.send(Key::Char('i'))?;
    /// t.wait_until(|s| s.cursor_shape() == CursorShape::Bar)?; // it is in insert mode now
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`CursorShape::Default`] means that the program has not asked for one, or has reset the
    /// terminal since. A program that gives the shape back at its end mostly makes it a [`Block`](CursorShape::Block). The shape is
    /// not in a snapshot.
    #[doc(alias("caret", "bar", "beam", "block", "underline", "insert mode", "vim"))]
    #[must_use]
    pub fn cursor_shape(&self) -> CursorShape {
        match self.state.cursor_style {
            None => CursorShape::Default,
            Some(0..=2) => CursorShape::Block,
            Some(3..=4) => CursorShape::Underline,
            Some(5..=6) => CursorShape::Bar,
            // Mode 12 alone, which names no shape. The tracker stores
            // nothing else; another value would be one it declined to
            // interpret, and guessing a shape here is the one thing this
            // accessor must not do.
            Some(_) => CursorShape::Default,
        }
    }

    /// Says whether the program wants a blinking cursor, or `None` if it has not said
    /// anything. [`cursor_shape`](Self::cursor_shape) has
    /// [an example](Self::cursor_shape) of the same kind.
    ///
    /// Two sequences decide that, the one for the shape and the mode 12, and the last one
    /// counts.
    #[doc(alias("caret", "blinking"))]
    #[must_use]
    pub fn cursor_blink(&self) -> Option<bool> {
        cursor_blinks(self.state.cursor_style)
    }

    /// Says whether the program is on the alternate screen, the one for full-screen programs.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.alternate_screen())?;
    /// t.send(termlens::Key::Char('q'))?;
    /// t.wait_exit()?;
    /// assert!(!t.screen().alternate_screen(), "it has given the screen back");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows) on Windows Server 2022.
    #[doc(alias("fullscreen", "full screen", "smcup", "1049"))]
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.state.alternate_screen
    }

    /// Says whether the program wants a paste as one piece (mode 2004).
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.bracketed_paste())?;
    /// t.paste("two\nlines")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`Terminal::paste`](crate::Terminal::paste) looks at this itself.
    #[doc(alias("mode 2004", "clipboard"))]
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.state.bracketed_paste
    }

    /// Says which events of the mouse the program wants, or [`MouseMode::None`].
    ///
    /// ```no_run
    /// # use termlens::MouseMode;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.mouse_mode() != MouseMode::None)?; // a click is possible now
    /// t.click(10, 4)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A terminal knows one such mode at a time, and the last one counts.
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows) on Windows Server 2022.
    #[doc(alias("mouse tracking", "mouse capture"))]
    #[must_use]
    pub fn mouse_mode(&self) -> MouseMode {
        self.state.mouse
    }

    /// Returns all mouse modes that the program has switched on, as a set.
    /// [`mouse_mode`](Self::mouse_mode) has [an example](Self::mouse_mode), and is what
    /// mostly is needed.
    ///
    /// Use the set to test that a program asks for no more than it needs. Switching off one
    /// of them switches off all, as in xterm.
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows) on Windows Server 2022.
    #[doc(alias("mouse tracking", "mouse capture"))]
    #[must_use]
    pub fn mouse_modes(&self) -> MouseModes {
        self.state.mouse_modes
    }

    /// Says whether the program wants to know when its window gets or loses the focus (mode
    /// 1004). [`Terminal::focus_out`](crate::Terminal::focus_out) has
    /// [an example](crate::Terminal::focus_out).
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows).
    #[doc(alias("mode 1004", "blur"))]
    #[must_use]
    pub fn focus_events(&self) -> bool {
        self.state.focus_events
    }

    /// Says whether the program wants the arrow keys in their other form (DECCKM).
    /// [`Terminal::send`](crate::Terminal::send) looks at this itself, and has
    /// [an example](crate::Terminal::send) with an arrow key.
    #[doc(alias("DECCKM", "arrow keys"))]
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.state.application_cursor
    }

    /// Says whether a new character pushes the rest of its row to the right (IRM).
    /// [`alternate_screen`](Self::alternate_screen) has
    /// [an example](Self::alternate_screen) of a check that a mode is off at the end.
    ///
    /// This is a mode of the terminal, and not the one of an editor such as vim.
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows).
    #[doc(alias = "IRM")]
    #[must_use]
    pub fn insert_mode(&self) -> bool {
        self.state.insert_mode
    }

    /// Says whether a line that is too long goes on in the next row (DECAWM). It does so at
    /// first. A program can switch that off, and then such a line ends in the last column.
    ///
    /// Some programs, such as `fzf`, switch it off while they draw. One that ends without
    /// switching it on again leaves a shell behind that cuts long lines off. A test finds that:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf '\033[?7ldrawn'; read line; printf '\033[?7h'"]).spawn("sh")?;
    /// # t.wait_until(|s| !s.line_wrap())?;
    /// # t.send(termlens::Key::Enter)?;
    /// t.wait_exit()?;
    /// assert!(t.screen().line_wrap(), "long lines are still cut off");
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows).
    #[doc(alias("autowrap", "DECAWM", "long line", "overflow"))]
    #[must_use]
    pub fn line_wrap(&self) -> bool {
        self.state.line_wrap
    }
}

/// # Title, links, clipboard, bell, pictures
///
/// These are not part of the picture, and so not of a snapshot either. Ask for them by
/// name.
impl Screen {
    /// Returns the title of the window, or an empty text while the program has set none.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf '\033]0;draft.txt - editor\007'; read line"])
    /// #     .spawn("sh")?;
    /// let s = t.wait_until(|s| !s.title().is_empty())?;
    /// assert_eq!(s.title(), "draft.txt - editor");
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Most full-screen programs put the title aside at their start and give it back at their
    /// end (`CSI 22 t` and `CSI 23 t`). After such a program, this is the title from before it
    /// again.
    ///
    /// Of a title longer than 64 KiB only the beginning is kept, and
    /// [`unsupported`](Self::unsupported) lists it.
    #[doc(alias("window title", "tab"))]
    #[must_use]
    pub fn title(&self) -> &str {
        &self.state.title
    }

    /// Returns the links that the program has drawn, the oldest first. On the screen a link
    /// looks like any other text, so this is the only way to see where it leads.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf 'see \033]8;;https://example.com/a\033\\docs\033]8;;\033\\ here'; read line"])
    /// #     .spawn("sh")?;
    /// let s = t.wait_until(|s| s.contains("see docs here"))?;
    /// assert!(s.links().iter().any(|l| {
    ///     l.label() == Some("docs") && l.uri() == "https://example.com/a"
    /// }));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A program that draws again adds its links again. So ask with `any`, as here, and not
    /// for the number. The last 64 are kept. A link longer than 64 KiB is left out, and
    /// [`unsupported`](Self::unsupported) lists it.
    #[doc(alias("hyperlink", "url", "OSC 8", "uri"))]
    #[must_use]
    pub fn links(&self) -> &[Link] {
        &self.state.links
    }

    /// Returns what the program has copied to the clipboard last, or `None`.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.send(termlens::Key::Char('y'))?; // copy
    /// t.wait_until(|s| s.clipboard().is_some_and(|c| c.text() == Some("the title")))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// It works for programs that send the text to the terminal (`OSC 52`). Your own clipboard
    /// stays as it is. If a program wants to read the clipboard, it gets no answer, and a wait
    /// that fails names the question.
    #[doc(alias("copy", "OSC 52", "yank"))]
    #[must_use]
    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.state.clipboard.as_deref()
    }

    /// Counts how often the program has rung the bell.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let before = t.screen().bells();
    /// t.send(termlens::Key::Char('x'))?; // no such command
    /// t.wait_until(|s| s.bells() == before + 1)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Often it is the only answer to a wrong key.
    #[doc(alias("beep", "BEL", "sound"))]
    #[must_use]
    pub fn bells(&self) -> u64 {
        self.state.bells
    }

    /// Counts how often the program has made the screen flash, instead of a beep.
    /// [`bells`](Self::bells) has [an example](Self::bells) of such a count.
    ///
    /// `flash()` of ncurses and `tput flash` swap the colours of the whole screen for a moment
    /// (`CSI ? 5 h`, then `CSI ? 5 l`), and that counts once the colours are back. In tmux they
    /// send `ESC g`, which counts too.
    #[doc(alias = "flash")]
    #[must_use]
    pub fn visual_bells(&self) -> u64 {
        self.state.visual_bells
    }

    /// Returns the pictures that the program has sent, as sixel or in the way of kitty.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.wait_until(|s| s.contains("diagram"))?;
    /// assert!(s.graphics().is_empty(), "no pictures on a terminal without them");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// They are not drawn into the screen. To test a program that draws some, tell it that it
    /// may: [`TerminalBuilder::graphics`](crate::TerminalBuilder::graphics).
    /// [`GraphicsSeen`](crate::GraphicsSeen) has the place, the size and the data of each.
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows).
    #[doc(alias("sixel", "kitty", "image", "picture"))]
    #[must_use]
    pub fn graphics(&self) -> GraphicsSeen {
        self.state.graphics.clone()
    }

    /// Counts the complete pictures that the program has drawn.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let before = t.screen().repaints();
    /// t.scroll(0, 0, termlens::Scroll::Down)?;
    /// let frame = t.wait_frame(|s| s.contains("row 2"))?;
    /// assert_eq!(frame.repaints() - before, 1, "one step of the wheel, one picture");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// So a test can notice that a program draws five times for one key, which nobody sees on
    /// the screen. A picture in which nothing has changed counts as well.
    ///
    /// Only programs that mark their complete pictures can be counted, as for
    /// [`wait_frame`](crate::Terminal::wait_frame). For others it is 0.
    #[doc(alias("frames", "synchronized update", "redraw", "flicker"))]
    #[must_use]
    pub fn repaints(&self) -> u64 {
        self.state.repaints
    }

    /// Lists what the program has sent and termlens does not know. The screen can then differ
    /// from that of a real terminal.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf '\033[5itext'; read line"]).spawn("sh")?;
    /// let s = t.wait_until(|s| s.contains("text"))?;
    /// assert_eq!(s.unsupported(), ["^[[5i"]); // `^[` is the Esc character
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// With `assert!(s.unsupported().is_empty())` a test notices that a program begins to use
    /// such a sequence.
    ///
    /// Each sequence is listed once, the first 32, and
    /// [`overflow`](Unsupported::overflow) counts the rest. Long ones are cut. A sequence that
    /// changes nothing is not listed: many programs switch off what was never on. A request for
    /// another window size is, because the test decides the size. So is a title, a link or a
    /// copied text that is too long to be kept.
    ///
    /// **Windows:** needs [Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/docs/LIMITATIONS.md#windows).
    #[doc(alias("unknown sequence", "escape sequence", "ignored"))]
    // `no_run` for that reason: the doctest suite also runs on Windows. The
    // behaviour is pinned in `tests/unsupported.rs`, which is `ignore`d there.
    #[must_use]
    pub fn unsupported(&self) -> Unsupported<'_> {
        Unsupported {
            retained: &self.state.unsupported,
            overflow: self.state.unsupported_overflow,
        }
    }
}

impl Screen {
    pub(crate) fn from_parts(
        cols: u16,
        rows: u16,
        cursor_row: u16,
        cursor_col: u16,
        cursor_visible: bool,
        cells: Vec<Cell>,
        state: TermState,
    ) -> Self {
        debug_assert_eq!(cells.len(), usize::from(cols) * usize::from(rows));
        let cells = in_rows(cells, cols);
        Self::from_rows(cols, cells, (cursor_row, cursor_col, cursor_visible), state)
    }

    /// The same of rows, each `cols` wide, that other screens may share.
    pub(crate) fn from_rows(
        cols: u16,
        cells: Arc<[Arc<Row>]>,
        (cursor_row, cursor_col, cursor_visible): (u16, u16, bool),
        state: TermState,
    ) -> Self {
        debug_assert!(cells.iter().all(|row| row.len() == usize::from(cols)));
        Self {
            cols,
            rows: u16::try_from(cells.len()).unwrap_or(u16::MAX),
            cursor_row,
            cursor_col,
            cursor_visible,
            cells,
            state: Arc::new(state),
        }
    }

    /// Whether two snapshots show the same picture: size, cursor and every
    /// cell. Deliberately not `==`, which also compares the out-of-band
    /// state — bells, repaints, the title — none of which is a picture.
    /// This is what `wait_stable` watches.
    pub(crate) fn same_picture(&self, other: &Screen) -> bool {
        same_cursor(self.cursor(), other.cursor()) && self.same_cells(other)
    }

    /// Whether two snapshots hold the same cells: the same size, and every
    /// cell's text, width and style alike. The cursor is left out, so a
    /// cursor hidden or moved is no difference here: it draws nothing in a
    /// cell. This is what `resize_and_wait` compares the grid against the
    /// one a resize left (#788).
    pub(crate) fn same_cells(&self, other: &Screen) -> bool {
        self.cols == other.cols
            && self.rows == other.rows
            && (Arc::ptr_eq(&self.cells, &other.cells) || self.cells == other.cells)
    }

    /// Whether nothing is to be seen on it but what a new terminal shows: no
    /// text, no colour or attribute, and the cursor at the top left or
    /// hidden, wherever it is then.
    pub(crate) fn is_untouched(&self) -> bool {
        let blank = Style::default();
        (!self.cursor_visible || (self.cursor_row, self.cursor_col) == (0, 0))
            && self
                .cells
                .iter()
                .flat_map(|row| row.iter())
                .all(|cell| cell.contents.trim().is_empty() && cell.style == blank)
    }

    /// Stamp the repaint count onto a freshly built snapshot.
    ///
    /// The count lives on the terminal, not the emulator: it is the same
    /// counter `wait_frame`'s cursor is built on, and a second one in the
    /// emulator could drift from it.
    pub(crate) fn with_repaints(mut self, repaints: u64) -> Self {
        // Called on a snapshot nobody else holds yet, so `make_mut` mutates
        // in place rather than cloning.
        Arc::make_mut(&mut self.state).repaints = repaints;
        self
    }

    /// The same with other counts of bells rung and flashed: those there are
    /// by now, on a screen a terminal still shows inside a DEC 2026 update.
    pub(crate) fn with_bells(mut self, (bells, visual_bells): (u64, u64)) -> Self {
        if (self.state.bells, self.state.visual_bells) != (bells, visual_bells) {
            let state = Arc::make_mut(&mut self.state);
            (state.bells, state.visual_bells) = (bells, visual_bells);
        }
        self
    }

    /// Where history row `row` is stored, so a test can tell a history two
    /// snapshots share from two equal copies (#856).
    #[cfg(test)]
    pub(crate) fn history_slot(&self, row: usize) -> *const Arc<str> {
        &self.state.scrollback[row]
    }

    /// The rows, for a test to tell those that screens share from equal ones.
    #[cfg(test)]
    pub(crate) fn shared_rows(&self) -> &[Arc<Row>] {
        &self.cells
    }

    /// The retained history's text, for a test to tell its rows apart by
    /// where they are stored.
    #[cfg(test)]
    pub(crate) fn history_text(&self) -> &HistoryRows<Arc<str>> {
        &self.state.scrollback
    }

    /// What this keeps in memory of the history and `later`, a later screen
    /// of the same terminal, does not, as the number of cells that take as
    /// much: a row's width where styles are retained, and two or three for
    /// the text of 80 columns (#922).
    pub(crate) fn history_beyond(&self, later: &Self) -> usize {
        // The row's place in its chunk and the counts of its allocation,
        // two words each.
        let words = 4 * std::mem::size_of::<usize>();
        let text = |row: &Arc<str>| (row.len() + words).div_ceil(std::mem::size_of::<Cell>());
        let rows = self.state.scrollback.let_go_by(&later.state.scrollback);
        let styled = match (&self.state.scrollback_cells, &later.state.scrollback_cells) {
            (Some(rows), Some(later)) => rows.let_go_by(later).map(|row| row.len()).sum(),
            _ => 0,
        };
        rows.map(text).sum::<usize>() + styled
    }

    /// How many rows have scrolled off the top of the main screen and are
    /// not back on it, retained or not: what the note of a failed wait gives
    /// (#955).
    pub(crate) fn rows_scrolled_off(&self) -> u64 {
        self.state.scrollback.scrolled_off()
    }

    /// Per column of `row`, whether its cell satisfies `style`. A wide
    /// character's continuation cell takes the verdict of the cell before
    /// it, the one holding the character, so the character is in or out
    /// whole; `style` is never asked about the continuation itself, whose
    /// contents are empty. A continuation with no wide character before it
    /// is asked about like any other cell.
    fn cells_where(&self, row: u16, style: &impl Fn(&Cell) -> bool) -> Vec<bool> {
        let mut taken: Vec<bool> = Vec::with_capacity(usize::from(self.cols));
        for col in 0..self.cols {
            let cell = self.cell(row, col).expect("row and column are in bounds");
            let continues = col > 0
                && cell.is_wide_continuation()
                && self.cell(row, col - 1).is_some_and(Cell::is_wide);
            let verdict = if continues {
                taken[usize::from(col - 1)]
            } else {
                style(cell)
            };
            taken.push(verdict);
        }
        taken
    }

    /// The one scan behind [`find`](Self::find), [`find_all`](Self::find_all),
    /// [`find_all_styled`](Self::find_all_styled) and
    /// [`mask_matching`](Self::mask_matching): every non-overlapping
    /// match of `needle` in reading order, handed to `visit` until it
    /// returns `false`. One implementation, so they can never disagree about
    /// what matches — `find`'s rustdoc promises it agrees with `contains`,
    /// and a second scan would be a second thing to keep in agreement.
    ///
    /// `takes(row, col)` says whether the cell there may be part of a
    /// match. An occurrence covering a cell it refuses is not a match and
    /// uses up nothing, so the scan looks again one character on.
    ///
    /// `visit(at, cells)` gets the place of the match's first character, and
    /// the cells it covers: each row it touches, with the column of each byte
    /// it has there, so a cell of several bytes comes several times.
    fn for_each_match(
        &self,
        needle: &str,
        mut takes: impl FnMut(u16, u16) -> bool,
        mut visit: impl FnMut((u16, u16), &[(u16, &[u16])]) -> bool,
    ) {
        if needle.is_empty() {
            visit((0, 0), &[]);
            return;
        }
        let Some(needle) = search::literal(needle) else {
            return;
        };
        if !needle.contains('\n') {
            for (row, line) in (0..self.rows).zip(self.lines()) {
                let mut from = 0;
                while let Some(found) = line.find(&needle, from) {
                    let cols = line.cols(found.clone());
                    if !cols.iter().all(|&col| takes(row, col)) {
                        from = line.after(found.start);
                        continue;
                    }
                    if !visit((row, cols[0]), &[(row, cols)]) {
                        return;
                    }
                    from = found.end;
                }
            }
            return;
        }

        // Multi-row: the needle is a substring of `text()` — its first
        // segment ends a row (after the trailing-whitespace trim), the
        // middle segments equal whole rows, the last starts one.
        let segments: Vec<&str> = needle.split('\n').collect();
        let Ok(extra) = u16::try_from(segments.len() - 1) else {
            return;
        };
        let rows: Vec<&Line> = self.lines().collect();
        let accepts = |row: u16| {
            multirow_cells(&rows, &segments, row)
                .iter()
                .all(|&(at, cols)| cols.iter().all(|&col| takes(at, col)))
        };
        self.for_each_multirow_match(&rows, &segments, accepts, |row| {
            // The needle's first character: on this row for a non-empty
            // first segment, else the first character after the leading
            // newlines (start of a following row).
            let cells = multirow_cells(&rows, &segments, row);
            let at = match cells.iter().position(|(_, cols)| !cols.is_empty()) {
                Some(k) => (cells[k].0, cells[k].1[0]),
                None => (row + extra, 0),
            };
            visit(at, &cells)
        });
    }

    /// Every non-overlapping multi-row match of `segments`, reported as the
    /// row its **first** segment sits on. The shape such a needle has to
    /// have: the first segment ends a row (after the trailing-whitespace
    /// trim), the middle segments are whole rows, the last starts one. The
    /// first has to begin where a cell does, and the last to end where one
    /// does, as a match on one row has to.
    ///
    /// Non-overlapping in cells. After a match the scan resumes on the row
    /// it ended on, not below it — that row's last-segment cells are spent
    /// and the rest of it is not — and a match starting there is taken only
    /// when its first segment begins in a column after the last cell the
    /// previous match used (#670). On `xxxa`, `axxxa`, `axxx`, `"a\na"` is
    /// found at rows 0 and 1, sharing row 1 and no cell.
    ///
    /// `rows` is every row in searchable form, built once per
    /// call and shared with the caller, which needs the column maps. Each
    /// row used to be rebuilt for every candidate start row it was compared
    /// from, so the cost grew with the needle's height times the screen's
    /// (#647). The whole rows in the middle of the needle are found with
    /// one KMP pass over the rows, each row a symbol, so a tall needle over
    /// rows that nearly match costs a pass rather than a comparison per row
    /// per candidate.
    fn for_each_multirow_match(
        &self,
        rows: &[&Line],
        segments: &[&str],
        mut accept: impl FnMut(u16) -> bool,
        mut visit: impl FnMut(u16) -> bool,
    ) {
        let Ok(extra) = u16::try_from(segments.len().saturating_sub(1)) else {
            return;
        };
        let Some(last_start) = self.rows.checked_sub(extra) else {
            return;
        };
        if extra == 0 {
            // A needle with no newline is not a multi-row needle; the
            // callers never pass one, and `row += extra` would not advance.
            return;
        }
        let lines: Vec<&str> = rows.iter().map(|row| row.text()).collect();
        let (first, last) = (segments[0], segments[usize::from(extra)]);
        let middle = whole_rows_at(&lines, &segments[1..usize::from(extra)]);
        // The row the previous match ended on, and the column of the last
        // cell its last segment used there. Columns come from the row's own
        // map (`Row::line`), where every byte of a cell — a wide
        // character's, a mark's — maps to the cell's column, so "the same
        // cell" is a comparison of two columns and never of bytes or chars.
        let mut spent: Option<(u16, u16)> = None;
        let mut row = 0;
        while row < last_start {
            let at = usize::from(row);
            let matched = rows[at].ends_with(first) // first segment: suffix
                && middle[at + 1] // middle segments: whole rows
                && rows[at + usize::from(extra)].starts_with(last); // last: prefix

            // On the previous match's last row, a match may start only to
            // the right of the last cell that match used: its first segment
            // ends the row and the previous last segment starts it, so they
            // share a cell exactly when the first begins at or before that
            // column (#670). An empty segment uses no cell on the row, and
            // shares none.
            let shares_a_cell = matched
                && !first.is_empty()
                && spent.is_some_and(|(spent_row, spent_col)| {
                    let starts = rows[at].col(lines[at].len() - first.len());
                    spent_row == row && starts.is_some_and(|col| col <= spent_col)
                });
            // A candidate `accept` refuses is no match, so it spends
            // nothing: the next may start on the row below.
            if !matched || shares_a_cell || !accept(row) {
                row += 1;
                continue;
            }
            if !visit(row) {
                return;
            }
            // Non-overlapping: the rows above this match's last row are
            // spent. The scan resumes on that row, whose cells to the right
            // of the last segment are still free for the next match's first.
            row += extra;
            let used = last.len().checked_sub(1);
            spent = used.and_then(|byte| Some((row, rows[usize::from(row)].col(byte)?)));
        }
    }

    /// The masks' shared core: `hit(row, col, cell)` decides, `fill` is the
    /// replacement (`None` for a blank cell).
    fn masked(&self, mut hit: impl FnMut(u16, u16, &Cell) -> bool, fill: Option<char>) -> Screen {
        let width = usize::from(self.cols);
        let mut hits = Vec::with_capacity(width * self.cells.len());
        for (row, cells) in (0..).zip(self.cells.iter()) {
            for (col, cell) in (0..).zip(cells.iter()) {
                hits.push(hit(row, col, cell));
            }
        }
        self.apply_mask(hits, fill)
    }

    /// Whether the cell at `(row, col)` is a stranded wide character: wide,
    /// with no second column after it. vt100 0.16, behind every release up
    /// to 0.11.6, narrowed a row by cutting it, so files those releases
    /// wrote can hold one at the edge or, redrawn after, before other text
    /// (`docs/SNAPSHOT-FORMAT.md`, "Files of older versions"). It is one
    /// column on the grid and two in any font that draws its glyph.
    fn stranded(&self, row: u16, col: u16) -> bool {
        self.cell(row, col).is_some_and(Cell::is_wide)
            && !self
                .cell(row, col.saturating_add(1))
                .is_some_and(Cell::is_wide_continuation)
    }

    #[track_caller]
    fn apply_mask(&self, mut hits: Vec<bool>, fill: Option<char>) -> Screen {
        if let Some(fill) = fill {
            assert_eq!(
                unicode_width::UnicodeWidthChar::width(fill),
                Some(1),
                "a mask fill must be one column wide, and {fill:?} is not"
            );
        }
        // A masked wide character masks both of its columns, whichever of
        // the two was hit, so the row keeps its width. One a resize left
        // without its second column — a stranded cell, which files 0.11.6
        // and earlier wrote — has one column, and the cell
        // after it is a character of its own, never masked for it (#780).
        let contents = fill.map_or_else(String::new, String::from);
        let masked = |(row, hits): (&Arc<Row>, &mut [bool])| {
            if !hits.contains(&true) {
                return Arc::clone(row);
            }
            for i in 0..hits.len() {
                if !hits[i] {
                    continue;
                }
                if row[i].is_wide() && row.get(i + 1).is_some_and(Cell::is_wide_continuation) {
                    hits[i + 1] = true;
                }
                if row[i].is_wide_continuation() && i > 0 {
                    hits[i - 1] = true;
                }
            }
            let cells = row.iter().zip(hits).map(|(cell, hit)| {
                if *hit {
                    Cell::new(contents.clone(), *cell.style(), false, false)
                } else {
                    cell.clone()
                }
            });
            Arc::new(Row::new(cells.collect()))
        };
        let rows = self.cells.iter().zip(hits.chunks_mut(self.cols.into()));
        Screen {
            cells: rows.map(masked).collect(),
            ..self.clone()
        }
    }

    /// The rows as a literal needle is looked for in them, from the top.
    fn lines(&self) -> impl Iterator<Item = &Line> {
        self.cells.iter().map(|row| row.line())
    }
}

/// Pattern matching over the rows of the screen (feature `regex`).
///
/// The crate's position — assert on the rendered screen, not the byte
/// stream — is not weakened by matching a pattern against a *row of that
/// screen*: the match still lands on cells with coordinates. Matching is
/// per row over the row's text, NFC-folded and with the trailing whitespace
/// trimmed, so a pattern never spans rows
/// (a terminal has no row boundary a user reads across), and the column
/// reported is a cell column, mapped back through wide characters exactly
/// as [`find`](Self::find) does.
///
/// A pattern sees the characters of that text one by one, where a needle of
/// [`contains`](Self::contains) matches whole cells: `q` matches the base of
/// `q\u{353}`, and a presentation selector (U+FE0F) has to be in the
/// pattern, as in `⚠\u{fe0f}? Low`.
///
/// The pattern's literal text is folded to NFC as well, as a needle is, so
/// `regex::escape` of decomposed text (the form macOS keeps file names in)
/// matches it on screen. Only a run of characters written as themselves
/// and matched one after another is folded (under `(?x)`, across the white
/// space and comments between them), so the fold never changes
/// what the pattern means: a quantifier keeps the character it applies
/// to (`e\u{301}?` is still `e` and an optional mark), and a class
/// (`[e\u{301}]`) or a character written as an escape (`\u{301}`) is
/// taken as written. A base and a mark the pattern keeps apart that way
/// cannot match a row where NFC joined them into one character
/// (`\u{e9}`). A pattern whose fold changes it is matched as a copy
/// compiled with the default options: give flags inline, as `(?i)`,
/// rather than through `regex::RegexBuilder`, whose options a `Regex` does
/// not carry.
#[cfg(feature = "regex")]
#[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
impl Screen {
    fn for_each_regex_match(
        &self,
        re: &regex::Regex,
        mut visit: impl FnMut((u16, u16, String)) -> bool,
    ) {
        let re = nfc_regex(re);
        for (row, cells) in (0..).zip(self.cells.iter()) {
            let line = cells.pattern_line();
            for m in re.find_iter(line.text()) {
                let Some(col) = line.col(m.start()) else {
                    return;
                };
                if !visit((row, col, m.as_str().to_owned())) {
                    return;
                }
            }
        }
    }
}

/// `re` as a pattern over NFC-folded rows: itself when folding its literal
/// runs changes nothing, as in every ASCII pattern, and otherwise a copy
/// compiled from the pattern with those runs folded. The rows were folded
/// and the pattern was not, so `regex::escape("cafe\u{301}")` never matched
/// the `cafe\u{301}` that `contains` found on the same row (#847). That the
/// pattern's text is NFC does not say its runs are: under `(?x)` one goes on
/// across white space and comments (#960). A pattern that does not parse
/// with the default options, or whose fold does not compile, is used as
/// written rather than refused.
#[cfg(feature = "regex")]
fn nfc_regex(re: &regex::Regex) -> std::borrow::Cow<'_, regex::Regex> {
    let pattern = re.as_str();
    if pattern.is_ascii() {
        return std::borrow::Cow::Borrowed(re);
    }
    nfc_pattern(pattern)
        .and_then(|folded| regex::Regex::new(&folded).ok())
        .map_or(std::borrow::Cow::Borrowed(re), std::borrow::Cow::Owned)
}

/// `pattern` with each run of literals written as themselves folded to
/// NFC, or `None` when no run changes. Folding the pattern's whole text
/// was wrong: a quantifier applies to the one character before it, so
/// `cafe\u{301}?` ("cafe", then an optional mark) became `caf\u{e9}?`
/// ("caf", then an optional `\u{e9}`), and a class `[e\u{301}]` of two
/// characters became a class of one. So the pattern is parsed and only a
/// run of plain literals that the concatenation matches one after another
/// is folded: that is text the row holds as written, folded as the row
/// was. A literal a repetition applies to is a run of its own, so the mark
/// under `?` stays a mark; a class, and a character written as an escape
/// (`\u{301}`), are left as written, as the text fold left them.
#[cfg(feature = "regex")]
fn nfc_pattern(pattern: &str) -> Option<String> {
    let ast = regex_syntax::ast::parse::Parser::new()
        .parse(pattern)
        .ok()?;
    let mut edits = Vec::new();
    fold_literal_runs(&ast, &mut edits);
    if edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut at = 0;
    for (start, end, folded) in edits {
        out.push_str(pattern.get(at..start)?);
        out.push_str(&folded);
        at = end;
    }
    out.push_str(pattern.get(at..)?);
    Some(out)
}

/// Collect, in pattern order, `(start, end, replacement)` for each run of
/// verbatim literals in `ast` that NFC changes. The parser bounds the
/// nesting (250 deep by default), so this recursion is bounded too.
#[cfg(feature = "regex")]
fn fold_literal_runs(ast: &regex_syntax::ast::Ast, edits: &mut Vec<(usize, usize, String)>) {
    use regex_syntax::ast::{Ast, Literal, LiteralKind};
    fn verbatim(ast: &Ast) -> Option<&Literal> {
        match ast {
            Ast::Literal(lit) if lit.kind == LiteralKind::Verbatim => Some(lit),
            _ => None,
        }
    }
    match ast {
        Ast::Concat(concat) => {
            let mut run = Vec::new();
            for item in &concat.asts {
                if let Some(lit) = verbatim(item) {
                    run.push(lit);
                } else {
                    push_folded_run(&run, false, edits);
                    run.clear();
                    fold_literal_runs(item, edits);
                }
            }
            push_folded_run(&run, false, edits);
        }
        // Alone, a literal may be what a repetition applies to, so a fold
        // into more than one character (U+0344 is U+0308 U+0301) must stay
        // one atom.
        Ast::Literal(_) => {
            if let Some(lit) = verbatim(ast) {
                push_folded_run(&[lit], true, edits);
            }
        }
        Ast::Repetition(rep) => fold_literal_runs(&rep.ast, edits),
        Ast::Group(group) => fold_literal_runs(&group.ast, edits),
        Ast::Alternation(alt) => {
            for branch in &alt.asts {
                fold_literal_runs(branch, edits);
            }
        }
        _ => {}
    }
}

/// Record `run` folded to NFC, if that changes it, grouped when `atom`
/// and the fold is more than one character. The fold is written with
/// every character that is not alphanumeric as a `\x{…}` escape: an ASCII
/// one may be a meta character, and under `(?x)` a space, or a character
/// NFC maps to one (U+2000 is U+2002), would be skipped.
#[cfg(feature = "regex")]
fn push_folded_run(
    run: &[&regex_syntax::ast::Literal],
    atom: bool,
    edits: &mut Vec<(usize, usize, String)>,
) {
    use std::fmt::Write as _;
    use unicode_normalization::UnicodeNormalization as _;
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return;
    };
    let text: String = run.iter().map(|lit| lit.c).collect();
    if unicode_normalization::is_nfc(&text) {
        return;
    }
    let folded: Vec<char> = text.nfc().collect();
    let group = atom && folded.len() > 1;
    let mut out = String::with_capacity(text.len() + 8);
    if group {
        out.push_str("(?:");
    }
    for c in folded {
        if c.is_alphanumeric() {
            out.push(c);
        } else {
            let _ = write!(out, "\\x{{{:X}}}", u32::from(c));
        }
    }
    if group {
        out.push(')');
    }
    edits.push((first.span.start.offset, last.span.end.offset, out));
}

/// Clamp any range expression to `0..len`, as `(start, end)` exclusive.
///
/// # Panics
///
/// If the range runs backwards, naming the caller and the axis. See
/// [`Screen::rect_text`] for why this is a panic and not an error.
#[track_caller]
fn clamp_range(range: &impl RangeBounds<u16>, len: u16, axis: &str, caller: &str) -> (u16, u16) {
    let start = match range.start_bound() {
        Bound::Included(&s) => s,
        Bound::Excluded(&s) => s.saturating_add(1),
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&e) => e.saturating_add(1),
        Bound::Excluded(&e) => e,
        // An open end is "to the edge, wherever that is", so it never ends
        // before the start: `split..` on a screen narrowed below `split`
        // is an empty read, not a backwards range (#644).
        Bound::Unbounded => len.max(start),
    };
    // Checked on what the caller wrote, before clamping, so the message
    // quotes their numbers. Clamping cannot create an inversion: both
    // bounds are clamped to the same `len`.
    assert!(
        start <= end,
        "{caller}: {axis} range starts at {start} but ends at {end}"
    );
    (start.min(len), end.min(len))
}

/// The cells a multi-row match starting on `row` covers, as each of its
/// rows with the column of each byte matched there, top to bottom:
/// the shape [`Screen::for_each_multirow_match`] matches, where the first
/// segment ends its row, the last starts one and the rest are whole rows.
fn multirow_cells<'a>(rows: &[&'a Line], segments: &[&str], row: u16) -> Vec<(u16, &'a [u16])> {
    let last = segments.len().saturating_sub(1);
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            // The matcher took this match only where all its rows exist,
            // so `row + index` is a row of the screen.
            let at = row + index as u16;
            let line = rows[usize::from(at)];
            let len = line.text().len();
            let bytes = if index == 0 {
                len.saturating_sub(segment.len())..len
            } else if index == last {
                0..segment.len()
            } else {
                0..len
            };
            (at, line.cols(bytes))
        })
        .collect()
}

/// `at[p]` is whether `lines[p..p + pattern.len()]` equals `pattern` row for
/// row, for every `p` up to `lines.len()` inclusive (an empty pattern is
/// found everywhere). Knuth–Morris–Pratt with a row as the symbol, so it
/// makes at most about `2 * (lines.len() + pattern.len())` row comparisons
/// however often the rows nearly match (#647).
fn whole_rows_at(lines: &[&str], pattern: &[&str]) -> Vec<bool> {
    let mut at = vec![pattern.is_empty(); lines.len() + 1];
    if pattern.is_empty() {
        return at;
    }
    let same = |a: &str, b: &str| {
        #[cfg(test)]
        search_work::tick();
        a == b
    };
    // `fail[i]`: the length of the longest proper prefix of
    // `pattern[..=i]` that is also its suffix.
    let mut fail = vec![0; pattern.len()];
    let mut k = 0;
    for i in 1..pattern.len() {
        while k > 0 && !same(pattern[i], pattern[k]) {
            k = fail[k - 1];
        }
        if same(pattern[i], pattern[k]) {
            k += 1;
        }
        fail[i] = k;
    }
    let mut k = 0;
    for (i, line) in lines.iter().enumerate() {
        while k > 0 && !same(line, pattern[k]) {
            k = fail[k - 1];
        }
        if same(line, pattern[k]) {
            k += 1;
        }
        if k == pattern.len() {
            at[i + 1 - k] = true;
            k = fail[k - 1];
        }
    }
    at
}

/// A count of the work a search does — rows built and rows compared — for
/// the unit tests that hold multi-row search to linear cost (#647). A
/// count, not a clock, so the bound holds on any machine.
#[cfg(test)]
mod search_work {
    use std::cell::Cell;

    thread_local! {
        // Already `const`; see HOLDS_LIFECYCLE in terminal.rs for why the
        // lint still fires on illumos (#791).
        #[allow(clippy::missing_const_for_thread_local)]
        static WORK: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn tick() {
        WORK.with(|w| w.set(w.get() + 1));
    }

    /// The work `f` did on this thread.
    pub(super) fn of<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let before = WORK.with(Cell::get);
        let out = f();
        (out, WORK.with(Cell::get) - before)
    }
}

impl Style {
    /// True when every attribute is at its default.
    pub(crate) fn is_default(&self) -> bool {
        *self == Style::default()
    }

    /// Fixed-order tokens for the `styles:` block (see
    /// `docs/SNAPSHOT-FORMAT.md`).
    pub(crate) fn tokens(&self) -> String {
        // `Display for Color` is the token; the block only ever writes a
        // non-default one, since absence means default.
        fn color(prefix: &str, color: Color, out: &mut Vec<String>) {
            if color != Color::Default {
                out.push(format!("{prefix}={color}"));
            }
        }
        let mut tokens = Vec::new();
        color("fg", self.fg, &mut tokens);
        color("bg", self.bg, &mut tokens);
        // SGR order, which is the order the existing tokens were already
        // in — so a cell's tokens are unchanged unless it carries one of
        // the new attributes.
        for (on, name) in [
            (self.bold, "bold"),
            (self.dim, "dim"),
            (self.italic, "italic"),
            (self.underline, "underline"),
            (self.blink, "blink"),
            (self.reverse, "reverse"),
            (self.conceal, "conceal"),
            (self.strikethrough, "strikethrough"),
        ] {
            if on {
                tokens.push(name.to_owned());
            }
        }
        tokens.join(" ")
    }
}

/// [`Screen`] rendered with its styles — see [`Screen::with_styles`].
///
/// Nameable, so it can be stored, returned from a helper or taken as a
/// parameter rather than only passed straight to a snapshot macro:
///
/// ```
/// use termlens::{Screen, ScreenWithStyles};
///
/// fn styled(screen: &Screen) -> ScreenWithStyles<'_> {
///     screen.with_styles()
/// }
///
/// let screen = Screen::parse("size: 4x1  cursor: 0,0\nhi")?;
/// assert!(styled(&screen).to_string().ends_with("styles:\n(none)"));
/// # Ok::<(), termlens::Error>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ScreenWithStyles<'a> {
    screen: &'a Screen,
}

impl fmt::Display for ScreenWithStyles<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let screen = self.screen;
        write!(f, "{screen}\n\nstyles:")?;
        let mut any = false;
        for (row, cells) in screen.cells.iter().enumerate() {
            for (nth, (start, end, style)) in stretches(cells).enumerate() {
                any = true;
                match nth {
                    0 => write!(f, "\n{row}: {start}")?,
                    _ => write!(f, "; {start}")?,
                }
                if end > start {
                    write!(f, "-{end}")?;
                }
                write!(f, " {}", style.tokens())?;
            }
        }
        if !any {
            write!(f, "\n(none)")?;
        }
        Ok(())
    }
}

/// The stretches of a row whose cells look the same and not plain: the first
/// and the last column of each, and the style.
fn stretches(row: &[Cell]) -> impl Iterator<Item = (usize, usize, Style)> + '_ {
    let mut col = 0;
    std::iter::from_fn(move || loop {
        let start = col;
        let style = *row.get(start)?.style();
        let alike = row[start..]
            .iter()
            .take_while(|cell| *cell.style() == style);
        col += alike.count();
        if !style.is_default() {
            return Some((start, col - 1, style));
        }
    })
}

/// A screen as a failed test prints it: with its styles, for a highlighted row
/// can be all that the test waited for, and the text does not show it.
pub(crate) struct Printed<'a> {
    screen: &'a Screen,
    stretches: usize,
}

impl<'a> Printed<'a> {
    /// How many stretches are listed at most. On 100x30, the screens of 24
    /// programs of every kind had up to 100, and those of `top` 354. A picture
    /// in many colours has thousands, and their list would bury its text.
    const LISTED: usize = 500;

    pub(crate) fn new(screen: &'a Screen) -> Self {
        let stretches = screen.cells.iter().map(|row| stretches(row).count());
        Self {
            screen,
            stretches: stretches.sum(),
        }
    }

    /// How many stretches are not listed, where there are too many.
    pub(crate) fn left_out(&self) -> Option<usize> {
        (self.stretches > Self::LISTED).then_some(self.stretches)
    }
}

impl fmt::Display for Printed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.stretches {
            1..=Self::LISTED => self.screen.with_styles().fmt(f),
            _ => self.screen.fmt(f),
        }
    }
}

impl fmt::Debug for Screen {
    /// Writes the screen as text, in lines of its own inside `Screen(…)`, and not each cell by
    /// itself. So a failed assertion stays readable, and its screen can be copied into a file for
    /// `termlens render`. Its colours and styles come below the text, if it has up to 500
    /// stretches of them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let printed = Printed::new(self);
        write!(f, "Screen(")?;
        if let Some(stretches) = printed.left_out() {
            write!(f, "without its {stretches} stretches of colours and styles")?;
        }
        write!(f, "\n{printed}\n)")
    }
}

impl fmt::Display for Screen {
    /// Writes the screen in the format of a [saved
    /// screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md), without its
    /// styles: a line with the size and the cursor, and then the rows.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "size: {}x{}  cursor: ", self.cols, self.rows)?;
        if self.cursor_visible {
            write!(f, "{},{}", self.cursor_row, self.cursor_col)?;
        } else {
            write!(f, "hidden")?;
        }
        write!(f, "\n{}", self.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a screen from rows of text; `'*'` becomes a styled bold cell,
    /// wide characters get a proper continuation cell.
    fn screen(cols: u16, rows: u16, lines: &[&str]) -> Screen {
        use unicode_width::UnicodeWidthChar;

        let mut cells: Vec<Cell> = Vec::new();
        for r in 0..usize::from(rows) {
            let mut row_cells: Vec<Cell> = Vec::new();
            if let Some(line) = lines.get(r) {
                for ch in line.chars() {
                    // A zero-width combining mark joins the cell it modifies,
                    // which is what vt100 does: it appends combining
                    // characters to the cell currently being written rather
                    // than advancing. Modelling that here matters, because
                    // needle folding is per cell.
                    if ch.width().unwrap_or(1) == 0 {
                        if let Some(last) = row_cells.last_mut() {
                            let joined = format!("{}{ch}", last.contents());
                            *last = Cell::new(joined, *last.style(), last.is_wide(), false);
                            continue;
                        }
                    }
                    let wide = ch.width().unwrap_or(1) == 2;
                    let style = Style {
                        bold: ch == '*',
                        ..Style::default()
                    };
                    row_cells.push(Cell::new(ch.to_string(), style, wide, false));
                    if wide {
                        // As the emulator builds it: the continuation carries
                        // the leading cell's style (#218).
                        row_cells.push(Cell::new(String::new(), style, false, true));
                    }
                }
            }
            assert!(row_cells.len() <= usize::from(cols), "test line too long");
            while row_cells.len() < usize::from(cols) {
                row_cells.push(Cell::new(String::new(), Style::default(), false, false));
            }
            cells.extend(row_cells);
        }
        Screen::from_parts(cols, rows, 1, 2, true, cells, TermState::default())
    }

    /// A new terminal's screen, and one thing at a time on it: text, a colour,
    /// an attribute, a cursor elsewhere. A hidden cursor is nothing to see,
    /// wherever it is (#988).
    #[test]
    fn only_a_screen_with_nothing_on_it_is_untouched() {
        let untouched = |text: &str| Screen::parse(text).unwrap().is_untouched();
        assert!(untouched("size: 4x2  cursor: 0,0\n\n"));
        assert!(untouched("size: 4x2  cursor: hidden\n\n"));
        let mut hidden = Screen::parse("size: 4x2  cursor: 1,2\n\n").unwrap();
        assert!(!hidden.is_untouched());
        hidden.cursor_visible = false;
        assert!(hidden.is_untouched());
        for touched in [
            "size: 4x2  cursor: 0,0\n\n   E",
            "size: 4x2  cursor: 0,1\n\n",
            "size: 4x2  cursor: 1,0\n\n",
            "size: 4x2  cursor: 0,0\n\n\nstyles:\n1: 3 bg=1",
            "size: 4x2  cursor: 0,0\n\n\nstyles:\n0: 0 underline",
        ] {
            assert!(!untouched(touched), "{touched}");
        }
    }

    #[test]
    fn row_text_pads_blanks_and_skips_continuations() {
        let s = screen(10, 2, &["ab", "汉x"]);
        assert_eq!(s.row_text(0), "ab        ");
        // 汉 is wide: one char + continuation, then x, then 7 blanks.
        assert_eq!(s.row_text(1), "汉x       ");
    }

    #[test]
    #[should_panic(expected = "row_text: row 9 is outside the 2-row screen")]
    fn row_text_rejects_out_of_bounds_rows() {
        let _ = screen(10, 2, &["ab", "汉x"]).row_text(9);
    }

    #[test]
    fn text_strips_trailing_whitespace_per_line() {
        let s = screen(10, 3, &["ab", "", "c"]);
        assert_eq!(s.text(), "ab\n\nc");
    }

    #[test]
    fn contains_matches_across_rows() {
        let s = screen(10, 2, &["hello", "world"]);
        assert!(s.contains("hello"));
        assert!(s.contains("hello\nworld"));
        assert!(!s.contains("hello world"));
    }

    /// The trap: NFC and NFD render identically, so a needle that misses
    /// looks like content that is absent. Both directions, because the
    /// author's needle and the application's output can each be either.
    #[test]
    fn needles_match_across_normalization_forms() {
        let nfc = "caf\u{e9}";
        let nfd = "cafe\u{301}";

        let on_nfd = screen(10, 1, &[nfd]);
        assert!(on_nfd.contains(nfc), "NFC needle must find NFD text");
        assert!(on_nfd.contains(nfd));
        assert_eq!(on_nfd.find(nfc), Some((0, 0)));
        assert_eq!(on_nfd.find(nfd), Some((0, 0)));

        let on_nfc = screen(10, 1, &[nfc]);
        assert!(on_nfc.contains(nfd), "NFD needle must find NFC text");
        assert!(on_nfc.contains(nfc));
        assert_eq!(on_nfc.find(nfd), Some((0, 0)));

        // The grid still holds what the application sent: an observation is
        // not rewritten, and a test that means to assert on the form can.
        assert_eq!(on_nfd.text(), nfd);
        assert_eq!(on_nfc.text(), nfc);
        assert_ne!(on_nfd.text(), on_nfc.text());
    }

    /// A pattern is compared in NFC too, so the regex methods agree with
    /// `contains` and `mask_matching` in both directions (#847).
    #[cfg(feature = "regex")]
    #[test]
    fn patterns_match_across_normalization_forms() {
        let nfc = "caf\u{e9}";
        let nfd = "cafe\u{301}";
        for on in [nfc, nfd] {
            let s = screen(10, 1, &[&format!("{on} ok")]);
            for written in [nfc, nfd] {
                let re = regex::Regex::new(&regex::escape(written)).unwrap();
                assert!(s.matches(&re), "{written:?} on {on:?}");
                assert_eq!(s.find_match(&re), Some((0, 0, nfc.to_owned())));
                assert_eq!(s.find_all_matches(&re).len(), 1);
                assert_eq!(
                    s.mask_matches(&re, '#').row_text(0),
                    s.mask_matching(written, '#').row_text(0),
                );
                assert_eq!(s.mask_matches(&re, '#').row_text(0).trim_end(), "#### ok");
            }
        }
        // Flags given inline still apply to the folded copy.
        let s = screen(10, 1, &[&format!("{nfd} ok")]);
        let re = regex::Regex::new("(?i)CAFE\u{301} OK").unwrap();
        assert_eq!(s.find_match(&re), Some((0, 0, format!("{nfc} ok"))));
    }

    /// Under `(?x)` a run of literals goes on across the white space and the
    /// comments the match skips, so how the pattern is laid out does not say
    /// whether a base and its mark fold. The text of such a pattern can be
    /// in NFC while a run is not, and it was then used as written (#960).
    #[cfg(feature = "regex")]
    #[test]
    fn a_pattern_folds_across_what_verbose_mode_skips() {
        for (on, pattern) in [
            ("caf\u{e9}", "(?x) cafe\u{301} # with a comment"),
            ("caf\u{e9}", "(?x) caf e \u{301}"),
            ("caf\u{e9}", "(?x) caf e # the base\n \u{301} # its accent"),
            ("caf\u{e9}", "(?x: caf e \u{301} )"),
            // Jamo compose, and are no marks.
            ("\u{d55c}", "(?x) \u{1112} \u{1161} \u{11ab}"),
            // These never compose, and change places.
            ("q\u{353}\u{363}", "(?x) q \u{363} \u{353}"),
        ] {
            let s = screen(10, 1, &[&format!("{on} ok")]);
            let re = regex::Regex::new(pattern).unwrap();
            assert!(s.matches(&re), "{pattern:?}");
            assert_eq!(s.find_match(&re), Some((0, 0, on.to_owned())));
            assert_eq!(
                s.mask_matches(&re, '#').row_text(0),
                s.mask_matching(on, '#').row_text(0),
                "{pattern:?}"
            );
        }
        // White space before a quantifier is skipped as well, and what the
        // quantifier applies to is still a run of its own.
        let s = screen(10, 1, &["cafe ok"]);
        let re = regex::Regex::new("(?x) caf e \u{301} ? \\ ok").unwrap();
        assert_eq!(s.find_match(&re), Some((0, 0, "cafe ok".to_owned())));
    }

    /// The fold keeps the pattern's structure. Folding its whole text moved
    /// a quantifier from a mark onto the letter NFC joined it to:
    /// `cafe\u{301}?` read as `caf\u{e9}?`, so it matched `caf` on a row
    /// reading `cafe` and `caf\u{e9}` where it wants `cafe`, and a class of
    /// a base and a mark read as a class of one character.
    #[cfg(feature = "regex")]
    #[test]
    fn a_pattern_fold_leaves_quantifiers_and_classes_where_they_were() {
        let s = screen(12, 2, &["cafe menu", "caf\u{e9} ok"]);
        for pattern in ["cafe\u{301}?", "cafe\u{301}*"] {
            let re = regex::Regex::new(pattern).unwrap();
            assert_eq!(
                s.find_all_matches(&re),
                [(0, 0, "cafe".to_owned())],
                "{pattern:?}"
            );
            assert_eq!(s.mask_matches(&re, '#').row_text(0).trim_end(), "#### menu");
        }
        assert!(s.matches(&regex::Regex::new("cafe\u{301}? menu").unwrap()));
        let class = regex::Regex::new("cafe[e\u{301}] ").unwrap();
        assert!(!s.matches(&class), "no row has a second e");
        let class = regex::Regex::new("caf[e\u{301}] menu").unwrap();
        assert_eq!(s.find_match(&class), Some((0, 0, "cafe menu".to_owned())));
        // A lone literal that folds into two characters stays one atom
        // under its quantifier: U+0344 is U+0308 U+0301 in NFC.
        let s = screen(12, 1, &["q\u{344}\u{344} ok"]);
        let re = regex::Regex::new("q\u{344}+ ok").unwrap();
        assert_eq!(
            s.find_match(&re),
            Some((0, 0, "q\u{308}\u{301}\u{308}\u{301} ok".to_owned()))
        );
    }

    /// A mark with a precomposed form folds into its base: the screen is
    /// compared as `caf\u{e9}`, so it does not show `cafe`.
    #[test]
    fn a_folded_match_does_not_split_a_composed_character() {
        let on_nfd = screen(10, 1, &["cafe\u{301}"]);
        assert!(!on_nfd.contains("cafe"), "the screen shows caf\u{e9}");
        assert!(on_nfd.contains("caf"));
    }

    /// Columns must survive folding: NFD text is longer in bytes than its
    /// NFC form, so a naive offset would land in the wrong cell.
    #[test]
    fn folded_matches_still_report_real_columns() {
        // "e" + combining acute in cell 0, then a marker further along.
        let s = screen(10, 1, &["e\u{301}xyMARK"]);
        assert_eq!(s.find("MARK"), Some((0, 3)));
        assert_eq!(s.find("x"), Some((0, 1)));
        // Wide characters and folding together.
        let wide = screen(10, 1, &["\u{6c49}e\u{301}Z"]);
        assert_eq!(wide.find("Z"), Some((0, 3)));
    }

    #[test]
    fn find_reports_wide_aware_columns() {
        let s = screen(10, 2, &["abc", "汉字x"]);
        assert_eq!(s.find("bc"), Some((0, 1)));
        // 汉 occupies cols 0-1, 字 occupies 2-3, x sits at col 4.
        assert_eq!(s.find("x"), Some((1, 4)));
        assert_eq!(s.find("字"), Some((1, 2)));
        assert_eq!(s.find("missing"), None);
    }

    #[test]
    fn find_locates_multi_row_needles_like_contains() {
        let s = screen(10, 3, &["hello", "world", "again"]);
        assert_eq!(s.find("hello\nworld"), Some((0, 0)));
        assert_eq!(s.find("llo\nwor"), Some((0, 2)));
        assert_eq!(s.find("world\nagain"), Some((1, 0)));
        assert_eq!(s.find("o\nworld\nag"), Some((0, 4)));
        assert_eq!(s.find("hello\nagain"), None); // rows aren't consecutive
        assert_eq!(s.find("hell\nworld"), None); // "hell" doesn't end row 0
        assert_eq!(s.find("hello\nworl\nagain"), None); // middle must be whole
        assert_eq!(s.find("again\nmore"), None); // would run off the screen
                                                 // Trailing whitespace is trimmed per row, exactly like `contains`.
        assert_eq!(s.find("hello \nworld"), None);
        // A needle starting with '\n' reports its first real character.
        assert_eq!(s.find("\nworld"), Some((1, 0)));
        assert_eq!(s.find("\n"), Some((1, 0)));
        // Property: multi-row find agrees with contains.
        for needle in ["hello\nworld", "llo\nwor", "x\nworld", "\nagain"] {
            assert_eq!(s.find(needle).is_some(), s.contains(needle), "{needle:?}");
        }
    }

    #[test]
    fn single_row_find_agrees_with_contains_about_trailing_padding() {
        // `find` searched the row padded to the terminal width while
        // `contains` searched the trimmed text (#212), so a needle ending in
        // a space was found on a row where nothing followed the word.
        let s = screen(10, 2, &["Total:", "a b"]);
        for needle in [
            "Total:", "Total: ", "Total:  ", " ", "   ", "otal: ", "a b", "a b ", "b ",
        ] {
            assert_eq!(s.find(needle).is_some(), s.contains(needle), "{needle:?}");
        }
        assert_eq!(s.find("Total:"), Some((0, 0)));
        assert_eq!(s.find("Total: "), None);
        assert_eq!(s.find("a b"), Some((1, 0))); // an interior space still matches
        assert_eq!(s.find(" "), Some((1, 1))); // …and is the only space that does
    }

    #[test]
    fn multi_row_find_reports_wide_aware_columns() {
        let s = screen(10, 2, &["汉字x", "next"]);
        // 汉 = cols 0-1, 字 = cols 2-3, x = col 4.
        assert_eq!(s.find("字x\nnext"), Some((0, 2)));
        assert_eq!(s.find("x\nnext"), Some((0, 4)));
    }

    #[test]
    fn rect_text_slices_columns_and_rows() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        assert_eq!(s.rect_text(2..5, 0..2), "234\ncde");
        assert_eq!(s.rect_text(2..=4, 0..=1), "234\ncde"); // inclusive forms
        assert_eq!(s.rect_text(.., 2..), "xyz"); // trailing blanks trimmed
        assert_eq!(s.rect_text(8.., ..2), "89\nij");
        assert_eq!(s.rect_text(0..3, 5..9), ""); // rows clamp to nothing
        assert_eq!(s.rect_text(20..30, ..1), ""); // cols clamp to nothing
        assert_eq!(s.rect_text(.., ..), s.text()); // the whole screen
    }

    /// Both axes, because they used to disagree: a reversed column range
    /// returned a bare "\n" and a reversed row range returned "", and
    /// neither said anything was wrong.
    ///
    /// The bounds come from variables on purpose. A *literal* `3..0` is
    /// already caught by clippy's `reversed_empty_ranges`, so the case that
    /// reaches a running test is the computed one — which is also the shape
    /// a swapped-argument mistake actually takes.
    #[test]
    #[should_panic(expected = "rect_text: column range starts at 3 but ends at 0")]
    fn a_reversed_column_range_panics() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        let (from, to) = (3, 0);
        let _ = s.rect_text(from..to, 0..2);
    }

    #[test]
    #[should_panic(expected = "rect_text: row range starts at 2 but ends at 0")]
    fn a_reversed_row_range_panics() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        let (from, to) = (2, 0);
        let _ = s.rect_text(0..3, from..to);
    }

    /// The panic exists to catch a transposed `(col, row)` pair, so it has
    /// to name the method the caller actually called. These two fail if
    /// `mask_rect` ever goes back to borrowing `rect_text`'s name.
    #[test]
    #[should_panic(expected = "mask_rect: column range starts at 3 but ends at 0")]
    fn a_reversed_column_range_panics_in_mask_rect() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        let (from, to) = (3, 0);
        let _ = s.mask_rect(from..to, 0..2);
    }

    #[test]
    #[should_panic(expected = "mask_rect: row range starts at 2 but ends at 0")]
    fn a_reversed_row_range_panics_in_mask_rect() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        let (from, to) = (2, 0);
        let _ = s.mask_rect(0..3, from..to);
    }

    /// Out-of-range is not the same mistake and stays clamped: asking for
    /// more screen than exists is reasonable, asking backwards is not.
    #[test]
    fn out_of_range_bounds_still_clamp() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        assert_eq!(s.rect_text(8..99, ..1), "89");
        assert_eq!(s.rect_text(.., 1..99), "abcdefghij\nxyz");
        assert_eq!(s.rect_text(5..5, ..), "\n\n"); // empty but not inverted
    }

    /// A multi-row search does work linear in the screen and the needle,
    /// however tall the needle (#647). It rebuilt every row it compared,
    /// for every candidate start row, so on rows of `a` the needle
    /// `"a\n" * k + "b"` cost rows x k row builds where `contains` costs one
    /// pass. Counted, not timed: rows built plus rows compared.
    #[test]
    fn a_multi_row_search_costs_work_linear_in_the_screen_and_the_needle() {
        const ROWS: u16 = 1000;
        let mut lines = vec!["a"; usize::from(ROWS)];
        lines[usize::from(ROWS) - 1] = "b";
        let s = screen(40, ROWS, &lines);
        for k in [10_u16, 100, 400, 998] {
            let needle = format!("{}b", "a\n".repeat(usize::from(k)));
            let bound = 4 * (usize::from(ROWS) + usize::from(k));
            let expected = (ROWS - 1 - k, 0);
            let (found, work) = search_work::of(|| s.find(&needle));
            assert_eq!(found, Some(expected), "k = {k}");
            assert!(work <= bound, "find, k = {k}: {work} > {bound}");
            let (all, work) = search_work::of(|| s.find_all(&needle));
            assert_eq!(all, [expected], "k = {k}");
            assert!(work <= bound, "find_all, k = {k}: {work} > {bound}");
            let (masked, work) = search_work::of(|| s.mask_matching(&needle, '#'));
            assert_eq!(masked.row_text(ROWS - 1).trim_end(), "#", "k = {k}");
            assert_eq!(masked.row_text(ROWS - 2 - k).trim_end(), "a", "k = {k}");
            assert!(work <= bound, "mask_matching, k = {k}: {work} > {bound}");
            // And a needle that is nowhere: the rows of `a` all nearly match.
            let absent = format!("{}c", "a\n".repeat(usize::from(k)));
            let (none, work) = search_work::of(|| s.find(&absent));
            assert_eq!(none, None, "k = {k}");
            assert!(work <= bound, "find, absent, k = {k}: {work} > {bound}");
        }
    }

    /// A row is read for the first search and no other, whether that is of
    /// the same screen or of another one that shares the row (#1006). Counted,
    /// not timed.
    #[test]
    fn a_row_is_read_once_for_every_search_and_screen_that_has_it() {
        let s = screen(6, 3, &["one", "zwei", "h\u{e9}l\u{e0}"]);
        let (found, read) = search_work::of(|| s.find("h\u{e9}"));
        assert_eq!((found, read), (Some((2, 0)), 3));
        let (found, read) = search_work::of(|| (s.contains("two"), s.find_all("e")));
        assert_eq!((found, read), ((false, vec![(0, 2), (1, 2)]), 0));

        let masked = s.mask_rect(0..1, 1..2);
        let (found, read) = search_work::of(|| masked.find_all("ei"));
        assert_eq!((found, read), (vec![(1, 2)], 1));
        assert!(Arc::ptr_eq(&s.cells[0], &masked.cells[0]));
        assert!(!Arc::ptr_eq(&s.cells[1], &masked.cells[1]));
    }

    /// The middle rows of a needle are matched as a sequence of whole rows,
    /// overlapping candidates included: a pattern whose prefix recurs must
    /// still be found after a partial match fails (the KMP fallback).
    #[test]
    fn whole_rows_are_found_after_a_partial_match() {
        let lines = ["x", "a", "a", "b", "a", "a", "a", "b", "y"];
        let at = whole_rows_at(&lines, &["a", "a", "b"]);
        let starts: Vec<usize> = (0..at.len()).filter(|&p| at[p]).collect();
        assert_eq!(starts, [1, 5]);
        let at = whole_rows_at(&lines, &["a", "a"]);
        let starts: Vec<usize> = (0..at.len()).filter(|&p| at[p]).collect();
        assert_eq!(starts, [1, 4, 5]);
        assert!(whole_rows_at(&lines, &[]).iter().all(|&b| b));
        let s = screen(4, 9, &lines);
        assert_eq!(s.find_all("x\na\na\nb\na"), [(0, 0)]);
        assert_eq!(s.find_all("\na\na\nb\n"), [(1, 0), (5, 0)]);
    }

    /// An open end is "to the edge", so it clamps like an explicit one past
    /// it, rather than becoming the screen's length and then reading as
    /// ending before the start (#644): `rect_text(split.., ..)` on a pane
    /// narrowed below `split`.
    #[test]
    fn an_open_range_starting_past_the_edge_clamps() {
        let s = screen(10, 3, &["0123456789", "abcdefghij", "xyz"]);
        assert_eq!(s.rect_text(12..99, ..), "\n\n");
        assert_eq!(s.rect_text(12.., ..), "\n\n");
        assert_eq!(s.rect_text(10.., ..), "\n\n");
        assert_eq!(s.rect_text(.., 5..), "");
        assert_eq!(s.rect_text(.., 3..), "");
        use std::ops::Bound;
        assert_eq!(
            s.rect_text((Bound::Excluded(10), Bound::Unbounded), ..1),
            ""
        );
        assert!(s.mask_rect(12.., ..).diff(&s).is_empty());
        assert!(s.mask_rect(.., 5..).diff(&s).is_empty());
        // An explicit backwards range still panics; see the tests above.
    }

    #[test]
    fn rect_text_wide_characters_count_where_they_start() {
        let s = screen(10, 1, &["汉字x"]);
        assert_eq!(s.rect_text(0..2, ..), "汉");
        // Slicing in from the continuation side drops the cut character
        // (its leading cell is outside) and keeps the next one whole.
        assert_eq!(s.rect_text(1..3, ..), "字");
        assert_eq!(s.rect_text(4.., ..), "x");
    }

    #[test]
    fn find_by_scans_row_major_and_sees_styles() {
        let s = screen(10, 2, &["ab*", "c"]);
        assert_eq!(s.find_by(|c| c.style().bold), Some((0, 2)));
        assert_eq!(s.find_by(|c| c.contents() == "c"), Some((1, 0)));
        assert_eq!(s.find_by(|c| c.style().reverse), None);
    }

    #[test]
    fn cell_and_cursor_accessors() {
        let s = screen(10, 2, &["a*"]);
        assert_eq!(s.cell(0, 0).unwrap().contents(), "a");
        assert!(s.cell(0, 1).unwrap().style().bold);
        assert!(s.cell(2, 0).is_none());
        assert!(s.cell(0, 10).is_none());
        assert_eq!(s.cursor(), (1, 2, true));
        assert_eq!(s.size(), (10, 2));
        assert_eq!((s.cols(), s.rows()), (10, 2));
    }

    #[test]
    fn with_styles_renders_runs_in_fixed_token_order() {
        use unicode_width::UnicodeWidthChar as _;
        let mut cells: Vec<Cell> = Vec::new();
        let styled = Style {
            fg: Color::Indexed(4),
            bold: true,
            ..Style::default()
        };
        // Row 0: "hi" styled, rest default. Row 1: all default text.
        // Row 2: one reverse blank cell at col 3 (highlight past text).
        for ch in ['h', 'i'] {
            assert_eq!(ch.width(), Some(1));
            cells.push(Cell::new(ch.to_string(), styled, false, false));
        }
        for _ in 2..6 {
            cells.push(Cell::new(String::new(), Style::default(), false, false));
        }
        for ch in "plain ".chars() {
            cells.push(Cell::new(ch.to_string(), Style::default(), false, false));
        }
        for col in 0..6 {
            let style = if col == 3 {
                Style {
                    reverse: true,
                    ..Style::default()
                }
            } else {
                Style::default()
            };
            cells.push(Cell::new(String::new(), style, false, false));
        }
        let screen = Screen::from_parts(6, 3, 0, 0, true, cells, TermState::default());

        let rendered = screen.with_styles().to_string();
        let styles_block = rendered.split("\n\nstyles:\n").nth(1).unwrap();
        assert_eq!(styles_block, "0: 0-1 fg=4 bold\n2: 3 reverse");
        // The plain rendering is a strict prefix.
        assert!(rendered.starts_with(&screen.to_string()));
    }

    #[test]
    fn with_styles_on_a_default_screen_says_none() {
        let s = screen(10, 2, &["hello"]);
        let rendered = s.with_styles().to_string();
        assert!(rendered.ends_with("\n\nstyles:\n(none)"), "{rendered}");
    }

    #[test]
    fn with_styles_renders_rgb_and_merges_adjacent_runs() {
        let style = Style {
            bg: Color::Rgb(0x1e, 0x1e, 0x2e),
            ..Style::default()
        };
        let mut cells: Vec<Cell> = Vec::new();
        for ch in ['a', 'b', 'c'] {
            cells.push(Cell::new(ch.to_string(), style, false, false));
        }
        cells.push(Cell::new(String::new(), Style::default(), false, false));
        let screen = Screen::from_parts(4, 1, 0, 0, true, cells, TermState::default());
        let rendered = screen.with_styles().to_string();
        assert!(
            rendered.ends_with("styles:\n0: 0-2 bg=#1e1e2e"),
            "{rendered}"
        );
    }

    /// `==` is the same observation, counters included — stricter than the
    /// text rendering, which is the trap the doc names.
    #[test]
    fn equality_is_the_same_observation_not_the_same_rendering() {
        let a = screen(10, 2, &["hello"]);
        assert_eq!(a, a.clone(), "a clone observes the same instant");
        assert_eq!(a, screen(10, 2, &["hello"]), "built alike, equal");
        assert_ne!(a, screen(10, 2, &["hullo"]));

        // A bell changes no cell: the renderings agree, the screens do not.
        let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
        let quiet = Screen::from_parts(1, 1, 0, 0, true, cells.clone(), TermState::default());
        let rung = Screen::from_parts(
            1,
            1,
            0,
            0,
            true,
            cells,
            TermState {
                bells: 1,
                ..TermState::default()
            },
        );
        assert_eq!(quiet.to_string(), rung.to_string());
        assert_ne!(quiet, rung);

        // A style is invisible to `to_string()` and visible to `==` — and to
        // the styled rendering, which is the comparison the doc points at.
        let bold = vec![Cell::new(
            "x".into(),
            Style {
                bold: true,
                ..Style::default()
            },
            false,
            false,
        )];
        let styled = Screen::from_parts(1, 1, 0, 0, true, bold, TermState::default());
        assert_eq!(quiet.to_string(), styled.to_string());
        assert_ne!(quiet, styled);
        assert_ne!(
            quiet.with_styles().to_string(),
            styled.with_styles().to_string()
        );
    }

    #[test]
    fn display_format_matches_spec() {
        let s = screen(10, 2, &["hi"]);
        assert_eq!(format!("{s}"), "size: 10x2  cursor: 1,2\nhi\n");
    }

    /// The whole point of `TermState` is that it is invisible in the text
    /// rendering, so a release adding a fact to it cannot invalidate a
    /// checked-in snapshot. Asserted exactly, on two screens that differ in
    /// nothing else — the integration test cannot make this claim, because
    /// driving a shell to the second state also echoes a newline.
    #[test]
    fn the_cursor_shape_is_invisible_in_the_rendering() {
        let render = |cursor_style| {
            let state = TermState {
                cursor_style,
                ..TermState::default()
            };
            let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
            Screen::from_parts(1, 1, 0, 0, true, cells, state).to_string()
        };
        let plain = render(None);
        for style in 0..=DEFAULT_STEADY {
            assert_eq!(
                render(Some(style)),
                plain,
                "cursor style {style} changed the rendering"
            );
        }
        // The same claim for the other fact this release captures.
        let linked = TermState {
            links: Arc::new(vec![Link::open("https://example.invalid/a", Some("7"))]),
            ..TermState::default()
        };
        let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
        assert_eq!(
            Screen::from_parts(1, 1, 0, 0, true, cells, linked).to_string(),
            plain,
            "a hyperlink changed the rendering"
        );
        // …and the fact itself is still there to assert on.
        let state = TermState {
            cursor_style: Some(5),
            ..TermState::default()
        };
        let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
        let s = Screen::from_parts(1, 1, 0, 0, true, cells, state);
        assert_eq!(s.cursor_shape(), CursorShape::Bar);
        assert_eq!(s.cursor_blink(), Some(true));
    }

    #[test]
    fn state_accessors_report_the_captured_state_and_stay_out_of_display() {
        let default = screen(4, 1, &["x"]);
        assert_eq!(default.title(), "");
        assert!(!default.alternate_screen());
        assert!(!default.bracketed_paste());
        assert!(!default.application_cursor());
        assert_eq!(default.mouse_mode(), MouseMode::None);
        assert!(default.clipboard().is_none());
        assert_eq!(default.cursor_shape(), CursorShape::Default);
        assert_eq!(default.cursor_blink(), None);
        assert!(default.links().is_empty());

        let state = TermState {
            title: Arc::from("my app"),
            alternate_screen: true,
            bracketed_paste: true,
            application_cursor: true,
            mouse: MouseMode::AnyMotion,
            mouse_modes: MouseModes::from_bits(0b1110),
            clipboard: Some(Arc::new(Clipboard::new("c", Some("copied".into())))),
            bells: 3,
            focus_events: true,
            cursor_style: Some(6),
            links: Arc::new(vec![{
                let mut l = Link::open("https://example.invalid/a", Some("7"));
                l.close(Some("docs".into()));
                l
            }]),
            graphics: GraphicsSeen::for_test(1, 1, 2, 160),
            repaints: 9,
            scrollback: vec![Arc::from("scrolled away")].into(),
            ..TermState::default()
        };
        let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
        let s = Screen::from_parts(1, 1, 0, 0, true, cells, state);
        assert_eq!(s.title(), "my app");
        assert!(s.alternate_screen() && s.bracketed_paste() && s.application_cursor());
        assert_eq!(s.mouse_mode(), MouseMode::AnyMotion);
        let modes = s.mouse_modes();
        assert_eq!(
            modes.iter().collect::<Vec<_>>(),
            [
                MouseMode::PressRelease,
                MouseMode::ButtonMotion,
                MouseMode::AnyMotion
            ]
        );
        assert!(modes.contains(MouseMode::ButtonMotion) && !modes.contains(MouseMode::Press));
        assert!(!modes.contains(MouseMode::None) && !modes.is_empty() && modes.len() == 3);
        assert_eq!(
            format!("{modes:?}"),
            "{PressRelease, ButtonMotion, AnyMotion}"
        );
        assert!(
            default.mouse_modes().is_empty() && default.mouse_modes().contains(MouseMode::None)
        );
        let clip = s.clipboard().expect("captured");
        assert_eq!((clip.targets(), clip.text()), ("c", Some("copied")));
        assert_eq!(s.scrollback_rows(), 1);
        assert_eq!(s.bells(), 3);
        // 6 is a steady bar: the shape and the blink are read apart.
        assert_eq!(s.cursor_shape(), CursorShape::Bar);
        assert_eq!(s.cursor_blink(), Some(false));
        let link = &s.links()[0];
        assert_eq!(link.uri(), "https://example.invalid/a");
        assert_eq!(
            (link.id(), link.label(), link.closed()),
            (Some("7"), Some("docs"), true)
        );
        assert!(s.focus_events());
        assert_eq!(s.repaints(), 9);
        assert_eq!(s.graphics().kitty(), 1);
        assert_eq!(s.graphics().sixel(), 1);
        assert_eq!(s.graphics().total(), 2);
        assert_eq!(s.graphics().deletes(), 2);
        assert_eq!(s.graphics().bytes(), 160);
        assert!(!s.graphics().is_empty());
        assert!(GraphicsSeen::default().is_empty());
        assert_eq!(s.scrollback_text(), "scrolled away");
        assert_eq!(s.full_text(), "scrolled away\nx");
        // Out-of-band state never leaks into the text format — including
        // history, so existing snapshot files stay valid now that
        // retention is on by default.
        assert_eq!(format!("{s}"), "size: 1x1  cursor: 0,0\nx");
    }
}
