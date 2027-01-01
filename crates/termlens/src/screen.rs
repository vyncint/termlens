//! The rendered screen grid: [`Screen`], [`Cell`], [`Style`], [`Color`].
//!
//! A [`Screen`] is an immutable snapshot of the emulated terminal at one
//! moment. It is a cheap-to-clone value type (the grid is behind an [`Arc`]),
//! so errors and assertions can carry whole screens around freely.

use std::fmt;
use std::ops::{Bound, Range, RangeBounds};
use std::sync::Arc;

use unicode_normalization::UnicodeNormalization;

use crate::graphics::GraphicsSeen;
use crate::width::{char_columns, columns};
pub(crate) use history::{HistoryRows, RowLog};

mod diff;
mod history;
mod parse;
mod render;
#[cfg(feature = "serde")]
mod serde_impl;

pub use diff::ScreenDiff;

/// A terminal color, as reported by the emulator.
///
/// Deliberately *not* `#[non_exhaustive]`, unlike [`Key`](crate::Key) and
/// [`Signal`](crate::Signal). The terminal colour model is closed —
/// default, a palette index, or 24-bit RGB, which is also exactly what
/// every VT emulator reports — so there is no fourth variant waiting to be
/// added, and `Color` is the one enum here that downstream code really
/// does `match` on. Leaving it exhaustive keeps those matches complete;
/// equality (`cell.style().fg == Color::Indexed(1)`) is unaffected either
/// way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Color {
    /// The terminal's default foreground/background.
    #[default]
    Default,
    /// A palette color (0–255).
    Indexed(u8),
    /// A 24-bit RGB color.
    Rgb(u8, u8, u8),
}

impl fmt::Display for Color {
    /// The token the `styles:` block of the snapshot format writes
    /// (`docs/DESIGN.md` §3): a palette index as decimal (`4`), an RGB
    /// colour as `#rrggbb` (`#1e1e2e`). [`Color::Default`] renders as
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

/// Visual attributes of a [`Cell`].
///
/// Inspect them per cell via [`Cell::style`], or snapshot them wholesale
/// with [`Screen::with_styles`] (plain snapshots stay text-only).
/// More terminal attributes may be added in future releases. To construct a
/// style for comparison, start from `Style::default()` and assign the fields
/// relevant to the assertion rather than using a struct literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Style {
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    // Serde emits fields in declaration order, so this is the JSON key
    // order, and `docs/DESIGN.md` §3 fixes it to SGR order — `blink`
    // before `reverse` is the pair that drifted (#381).
    /// Bold / increased intensity (`SGR 1`).
    ///
    /// `bold` and `dim` are two fields over **one** intensity state: the
    /// last of `SGR 1` and `SGR 2` written wins, so a cell never reports
    /// both, and `ESC[1;2m` reads as dim only. `SGR 22` clears whichever
    /// is set.
    pub bold: bool,
    /// Dim / decreased intensity (`SGR 2`). Shares one intensity state with
    /// [`bold`](Self::bold): last write wins, never both.
    pub dim: bool,
    /// Italic.
    pub italic: bool,
    /// Underline.
    pub underline: bool,
    /// Blinking (`SGR 5`/`6`; the two rates are not distinguished).
    pub blink: bool,
    /// Reverse video (foreground and background swapped).
    pub reverse: bool,
    /// Concealed: the cell holds text the terminal does not display
    /// (`SGR 8`) — a masked password field, typically.
    ///
    /// This is the attribute worth checking explicitly. Without it, a test
    /// asserting that a field is masked passes just as happily against an
    /// application that printed the secret in clear, because the two
    /// renderings are identical in the grid. [`Screen::cell`] still reports
    /// the underlying text, exactly as a real terminal holds it — what
    /// changes is that you can now tell the difference.
    pub conceal: bool,
    /// Struck through (`SGR 9`).
    pub strikethrough: bool,
}

/// Which mouse events the application asked its terminal to report.
///
/// Read it from a snapshot via [`Screen::mouse_mode`];
/// [`Terminal::click`](crate::Terminal::click) and
/// [`Terminal::scroll`](crate::Terminal::scroll) consult the same state to
/// encode exactly what the application expects.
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

/// The set of mouse tracking modes an application has enabled since
/// reporting was last turned off — what it *asked for*, as distinct from
/// the one protocol the terminal reports in, which is
/// [`Screen::mouse_mode`]. A reset of any of the four turns reporting off,
/// as in xterm, and empties the set with it. So does a reset of `?1001`,
/// highlight tracking, though termlens does not implement that mode and
/// [`Screen::unsupported`] lists a request to set it.
///
/// A terminal reports mouse events in exactly one protocol, so the four
/// tracking modes collapse into one value on the input path: enabling
/// `?1003` after `?1002` upgrades the reports, disabling either turns them
/// off. But an application enables them as a set — crossterm's
/// `EnableMouseCapture` sends `?1000`, `?1002` and `?1003` together — and
/// "did it ask for any-motion tracking, or only button-motion?" is a
/// question about that set. Whether hovering does anything at all hangs on
/// it, and a regression from `?1003` to `?1002` passes every test that
/// only reads the collapsed value while the last mode sent stays the same.
///
/// Read it from a snapshot via [`Screen::mouse_modes`]:
///
/// ```no_run
/// # fn main() -> termlens::Result<()> {
/// # let mut t = termlens::Terminal::builder().spawn("true")?;
/// use termlens::MouseMode;
/// t.wait_until(|s| s.mouse_modes().contains(MouseMode::AnyMotion))?;
/// # Ok(())
/// # }
/// ```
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

/// The shape of the cursor an application asked its terminal for with
/// `DECSCUSR` (`CSI Ps SP q`).
///
/// Read it from a snapshot via [`Screen::cursor_shape`], and whether it
/// blinks via [`Screen::cursor_blink`] — one parameter carries both, but
/// they are two facts and a test usually wants only one of them.
///
/// The shape is load-bearing behaviour rather than decoration: a modal
/// editor switches to a bar for insert and back to a block for normal, and
/// "the mode indicator says INSERT" and "the terminal was actually put into
/// insert" are different claims. It also makes the *restore* assertable — a
/// program that changes the cursor and never changes it back leaves the
/// user's terminal wrong after exit, the same class of defect
/// [`Screen::alternate_screen`] already catches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum CursorShape {
    /// The application never sent `DECSCUSR`, so the cursor is whatever the
    /// terminal draws by default.
    ///
    /// Deliberately not folded into [`Block`](CursorShape::Block): a
    /// terminal's default usually *is* a block, but "never asked" and
    /// "asked for a block" are different claims about the program, and only
    /// one of them survives a refactor that drops the escape.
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

/// What the emulator did not implement while producing a [`Screen`] — the
/// view [`Screen::unsupported`] returns.
///
/// Distinct sequence shapes, first seen first, in the form the timeout
/// messages use (`^[[20h` for `CSI 20 h`), at most 32 retained;
/// [`overflow`](Self::overflow) counts the distinct shapes beyond those (each
/// once, however often it is sent, exact up to 256 of them), so
/// a stream that invents thousands cannot grow a snapshot and "nothing was
/// dropped" is one check, [`is_empty`](Self::is_empty).
///
/// A view rather than a slice, so how the screen stores the list — cheap to
/// clone, today — is not part of the public API. `Copy`, borrowing the
/// screen; compares equal to an array or slice of `&str` when the retained
/// shapes match in order and nothing overflowed, so a pin reads
/// `assert_eq!(s.unsupported(), ["^[[59m"])` (a `ratatui` 0.30 application
/// resets underline colour on every frame, so `unsupported()` is
/// `["^[[59m"]` rather than empty).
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

    /// Whether `sequence` — in the same form, e.g. `"^[[5m"` — is among the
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
    /// `["^[[59m"]`, or `["^[[20h", …] (+8 more)` when shapes overflowed.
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
/// nothing overflowed — so `assert_eq!(s.unsupported(), ["^[[59m"])` pins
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

/// What an application copied with `OSC 52`, as observed at one snapshot.
///
/// Read it from a snapshot via [`Screen::clipboard`]. A toast on screen
/// proves the copy path ran; this proves the payload, which is usually the
/// behaviour actually under test.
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
    /// that are not valid UTF-8, or a payload past the capture bound. It is
    /// deliberately distinct from `Some("")`, which is a real write of
    /// nothing — the way an application clears the clipboard.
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

/// A hyperlink an application emitted with `OSC 8`, as observed at one
/// snapshot.
///
/// Read them from a snapshot via [`Screen::links`]. A hyperlink changes no
/// cell — the label is drawn exactly as unlinked text would be — so without
/// this a test asserting that a TUI linked an issue, a file or a doc page
/// **passes identically against an application that emitted no link at all,
/// or linked the wrong URL**. That is the failure
/// [`Screen::clipboard`] exists to prevent for `OSC 52`, in the same shape.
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

    /// The URI the application linked to, as it wrote it.
    ///
    /// Bytes that are not valid UTF-8 are replaced rather than refused: an
    /// `OSC 8` target is percent-encoded ASCII by construction, so a URI
    /// that is not text is already malformed, and a replacement character
    /// makes it compare unequal to whatever the test expected — which is
    /// the right outcome — while still showing what arrived.
    #[must_use]
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// The `id=` parameter, if the application gave one.
    ///
    /// Spans sharing an id are one logical link — the way a terminal knows
    /// that a path broken across two lines highlights as a single target —
    /// so grouping by this is how a multi-span link is asserted as one.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The text the link wrapped: what a reader sees and clicks.
    ///
    /// `None` means the label is not knowable, which is two situations that
    /// [`closed`](Self::closed) tells apart: the span is still open and has
    /// no final text yet, or the application wrote more while it was open
    /// than termlens keeps, so what was captured is a prefix and returning
    /// it as *the* label would be a lie. `Some("")` is a real link around
    /// no text at all.
    ///
    /// Control characters are not part of a label: a newline inside a span
    /// moves the cursor, it does not spell anything.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// Whether the application closed the span (`OSC 8 ; ; ST`).
    ///
    /// False is worth asserting against. A link left open is not a
    /// cosmetic slip: in a real terminal every character written afterwards
    /// joins it, so a whole screen becomes clickable and points at the
    /// wrong place.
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
            unsupported: Arc::from([] as [Arc<str>; 0]),
            unsupported_overflow: 0,
            visual_bells: 0,
        }
    }
}

/// One cell of the screen grid.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Cell {
    #[cfg_attr(feature = "serde", serde(deserialize_with = "serde_impl::contents"))]
    contents: String,
    style: Style,
    wide: bool,
    wide_continuation: bool,
}

impl Cell {
    pub(crate) fn new(contents: String, style: Style, wide: bool, wide_continuation: bool) -> Self {
        Self {
            contents,
            style,
            wide,
            wide_continuation,
        }
    }

    /// The cell's text: usually a single grapheme (possibly with combining
    /// characters). Empty for blank cells and for wide-continuation cells.
    #[must_use]
    pub fn contents(&self) -> &str {
        &self.contents
    }

    /// The cell's visual attributes.
    #[must_use]
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// True if the cell holds a double-width character (CJK, most emoji).
    /// The following cell is then a wide-continuation placeholder.
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.wide
    }

    /// True if this cell is the placeholder occupying the second column of a
    /// double-width character.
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

/// Where [`Screen::locate`] found a needle.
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
/// observes the same instant. Coordinates are `(row, col)`, zero-based,
/// with `(0, 0)` at the top left. [`Screen::size`] follows the terminal
/// convention of *columns × rows* instead — the same order as
/// [`TerminalBuilder::size`](crate::TerminalBuilder::size).
///
/// The [`Display`](fmt::Display) rendering is the snapshot format documented
/// in `docs/DESIGN.md`: a header line, then the grid with trailing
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
    cells: Arc<[Cell]>,
    state: Arc<TermState>,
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
        Self {
            cols,
            rows,
            cursor_row,
            cursor_col,
            cursor_visible,
            cells: cells.into(),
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

    /// Number of columns (the screen's width).
    #[must_use]
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Number of rows (the screen's height).
    #[must_use]
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Screen size as ([`cols`](Self::cols), [`rows`](Self::rows)) — width ×
    /// height, matching [`TerminalBuilder::size`](crate::TerminalBuilder::size).
    /// Note the order differs from cell addressing, which is `(row, col)`;
    /// prefer the named accessors when in doubt.
    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// Cursor position and visibility: `(row, col, visible)`.
    ///
    /// The position is what most callers want; for the visibility alone,
    /// [`cursor_visible`](Self::cursor_visible) says so at the call site
    /// instead of `.2`.
    #[must_use]
    pub fn cursor(&self) -> (u16, u16, bool) {
        (self.cursor_row, self.cursor_col, self.cursor_visible)
    }

    /// Whether the cursor is shown (`DECTCEM`, `CSI ? 25 h`/`l`) — the
    /// third element of [`cursor`](Self::cursor), on its own, so an
    /// assertion reads as what it checks:
    ///
    /// ```text
    /// assert!(!s.cursor_visible(), "a list view hides the cursor: {s}");
    /// ```
    ///
    /// The snapshot header renders this as `cursor: hidden`; a hidden
    /// cursor's position is still reported by `cursor()` but is not part
    /// of the picture [`diff`](Self::diff) compares.
    #[must_use]
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// The cursor shape the application asked for with `DECSCUSR`
    /// (`CSI Ps SP q`), or [`CursorShape::Default`] while it has never
    /// asked — which is a real state, and not the same as asking for a
    /// block.
    ///
    /// Like all out-of-band state this is invisible in the
    /// [`Display`](fmt::Display) rendering, so assert on it directly:
    ///
    /// ```text
    /// t.wait_until(|s| s.cursor_shape() == CursorShape::Bar)?;   // insert mode
    /// t.send(Key::Esc)?;
    /// t.wait_until(|s| s.cursor_shape() == CursorShape::Block)?; // and back
    /// ```
    ///
    /// A hard reset (`RIS`, `ESC c`) returns this to
    /// [`CursorShape::Default`] — a program that restores the cursor that
    /// way really has handed the terminal back its own default, and
    /// reporting the last `DECSCUSR` would claim otherwise.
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

    /// Whether the cursor the application asked for blinks.
    ///
    /// An application says so in two ways, and the last one counts, as in
    /// xterm: a `DECSCUSR` parameter, which carries the shape as well, and
    /// DEC private mode 12, which starts (`CSI ? 12 h`) and stops
    /// (`CSI ? 12 l`) the blinking and leaves the shape alone. ncurses
    /// sends the mode for `curs_set`, so an application that never sent a
    /// `DECSCUSR` can have an answer here while
    /// [`cursor_shape`](Self::cursor_shape) is [`CursorShape::Default`].
    ///
    /// `None` while the application has said neither, and again after a
    /// reset (`RIS` or `DECSTR`): the terminal's own default rate is not
    /// ours to claim. Shape and blink are two independent facts — an editor
    /// that wants a steady bar and gets a blinking one has a real bug, and
    /// it is invisible in the grid.
    #[must_use]
    pub fn cursor_blink(&self) -> Option<bool> {
        cursor_blinks(self.state.cursor_style)
    }

    /// The `OSC 8` hyperlinks the application emitted, oldest first.
    ///
    /// A hyperlink leaves the grid identical, so this is the only place the
    /// URL exists — the label renders as ordinary text and
    /// [`row_text`](Self::row_text) never sees the target:
    ///
    /// ```text
    /// $ printf 'see \033]8;;https://example.invalid/a\033\\docs\033]8;;\033\\ here\n'
    /// s.row_text(0).trim_end()           == "see docs here"
    /// s.links()[0].label()               == Some("docs")
    /// s.links()[0].uri()                 == "https://example.invalid/a"
    /// ```
    ///
    /// One entry per span *emitted*, not per distinct target: an
    /// application that redraws its links on every repaint appends them
    /// again each time. The log is bounded at the most recent 64 spans and
    /// evicts oldest-first, so the current frame's links are always present
    /// and an application that leaks links cannot grow this without limit.
    /// Assert with `.iter().any(…)` rather than on the length.
    ///
    /// Like all out-of-band state, links are invisible in the
    /// [`Display`](fmt::Display) rendering.
    #[must_use]
    pub fn links(&self) -> &[Link] {
        &self.state.links
    }

    /// The window title, as the application most recently set it (`OSC 0`
    /// or `OSC 2` — crossterm's `SetTitle`). Empty until the application
    /// sets one; `OSC 1` (icon name only) is ignored. termlens tracks the
    /// title itself, so it works regardless of the emulator backend.
    ///
    /// Like all out-of-band state, the title is not part of the
    /// [`Display`](fmt::Display) rendering — assert on it directly:
    /// `wait_until(|s| s.title() == "editor — draft.txt")`.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.state.title
    }

    /// True while the application has the alternate screen active (modes
    /// 47/1049) — the buffer full-screen TUIs switch to on startup and
    /// leave on exit, restoring the shell's scrollback.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.state.alternate_screen
    }

    /// True while bracketed paste (mode 2004) is enabled.
    /// [`Terminal::paste`](crate::Terminal::paste) consults this: the text
    /// then arrives as one paste event instead of a burst of key presses.
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.state.bracketed_paste
    }

    /// True while application cursor mode (DECCKM) is set.
    /// [`Terminal::send`](crate::Terminal::send) consults this: arrow keys
    /// then use their `ESC O` application forms.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.state.application_cursor
    }

    /// True while the application has focus reporting (mode 1004) enabled.
    /// [`Terminal::focus_in`](crate::Terminal::focus_in) and
    /// [`Terminal::focus_out`](crate::Terminal::focus_out) consult the same
    /// state, so a test can assert the application asked for focus events
    /// before trying to deliver one.
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)).
    /// Windows' own keeps the request back since Windows Server 2025 and makes
    /// one itself, so it says nothing about the application there.
    #[must_use]
    pub fn focus_events(&self) -> bool {
        self.state.focus_events
    }

    /// The protocol mouse events are reported in — [`MouseMode::None`]
    /// until the application enables a tracking mode.
    /// [`Terminal::click`](crate::Terminal::click) and
    /// [`Terminal::scroll`](crate::Terminal::scroll) consult the same
    /// state, so their reports always match what the application expects.
    ///
    /// One value, because a terminal reports in one protocol: the four
    /// tracking modes are mutually exclusive on the wire, the last one
    /// enabled wins, and disabling any of them turns reporting off. For the
    /// *set* the application asked for — which distinguishes an
    /// application that enabled `?1002` and `?1003` from one that enabled
    /// `?1003` alone — see [`mouse_modes`](Self::mouse_modes).
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own passes the request on only from an application that reads
    /// its input as escape sequences, which crossterm does not do there.
    #[must_use]
    pub fn mouse_mode(&self) -> MouseMode {
        self.state.mouse
    }

    /// Every mouse tracking mode the application has enabled since
    /// reporting was last turned off, as a set — see [`MouseModes`] for why
    /// the set and the reporting protocol are two different facts. A reset
    /// of any of the four (`CSI ? 1000 l`), or of `?1001`, ends reporting
    /// and empties the set, as xterm then holds no tracking mode (#832,
    /// #962).
    ///
    /// `DECRQM` answers each tracking mode from this same set, so an
    /// application that probes `?1002` while `?1003` is also on is told
    /// "set" rather than "not recognized".
    #[must_use]
    pub fn mouse_modes(&self) -> MouseModes {
        self.state.mouse_modes
    }

    /// The most recent `OSC 52` clipboard write observed at this snapshot,
    /// or `None` if the application has not copied anything yet.
    ///
    /// Snapshot state, so it follows snapshot rules: the value is what the
    /// clipboard held at this observation, which makes a
    /// [`wait_frame`](crate::Terminal::wait_frame) or
    /// [`wait_until`](crate::Terminal::wait_until) predicate over a
    /// clipboard write well-defined.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.clipboard().is_some_and(|c| c.text() == Some("the title")))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Clipboard *reads* (`OSC 52 ; c ; ?`) are a different sequence and
    /// are not answered: they stay named in timeout errors, so an
    /// application blocked on one is diagnosed rather than left hanging.
    #[must_use]
    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.state.clipboard.as_deref()
    }

    /// How many times the application has **completed a repaint** — a DEC
    /// 2026 synchronized update begun and ended — as of this observation.
    ///
    /// Monotonic, so the natural use is a delta around an action:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let before = t.screen().repaints();
    /// t.scroll(0, 0, termlens::Scroll::Down)?;
    /// let frame = t.wait_frame(|s| s.contains("row 2"))?;
    /// // One wheel notch must not become five repaints.
    /// assert_eq!(frame.repaints() - before, 1);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// **It counts repaints, not changes.** A Begin/End pair that altered no
    /// cell still counts, exactly as [`wait_frame`](crate::Terminal::wait_frame)
    /// treats it — and that is the property an amplification test depends
    /// on. "One input produced four repaints" is invisible to any content
    /// predicate, because every intermediate frame shows correct content.
    /// Only the count sees it.
    ///
    /// Zero for an application that never emits synchronized updates; there
    /// is nothing to count, not even its redraws.
    ///
    /// On a frame that [`wait_frame`](crate::Terminal::wait_frame) handed
    /// back, this is also the staleness check: the frame's count against
    /// `screen().repaints()` says how many repaints the live screen is
    /// ahead of the one you are asserting on.
    #[must_use]
    pub fn repaints(&self) -> u64 {
        self.state.repaints
    }

    /// How many times the application has rung the bell (`BEL`, `0x07`) as
    /// of this observation.
    ///
    /// A count rather than a flag, so "rang twice" is distinguishable from
    /// "rang once", and monotonic like [`repaints`](Self::repaints) so a test
    /// can take a delta around one action.
    ///
    /// The bell is often the *only* feedback a rejected input produces:
    /// "pressing an invalid key does nothing" and "pressing an invalid key is
    /// refused with a bell" are different behaviours, and without this they
    /// are the same screen.
    ///
    /// Only a `BEL` in ground state counts. The one that terminates an
    /// `OSC` string is punctuation, not a bell, and a `BEL` inside a
    /// DCS-class string is payload.
    #[must_use]
    pub fn bells(&self) -> u64 {
        self.state.bells
    }

    /// Inline graphics payloads the application has transmitted — kitty
    /// (`APC G … ST`) and sixel (`DCS q … ST`) — as of this observation.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.contains("diagram"))?;
    /// // A diagram must render as box art in every terminal, so it must
    /// // never go out as an image.
    /// assert!(t.screen().graphics().is_empty());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Observing is not rendering, and not a claim of support: DA1 goes on
    /// declining both protocols, which is precisely why an application that
    /// transmits one anyway is worth catching.
    ///
    /// The payloads themselves — placement, declared size, format, and with
    /// the `decode` feature the pixels — are on
    /// [`GraphicsSeen::payloads`](crate::GraphicsSeen::payloads).
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own passes no picture on.
    #[must_use]
    pub fn graphics(&self) -> GraphicsSeen {
        self.state.graphics.clone()
    }

    /// Escape sequences the emulator did not implement, so the grid below
    /// them is not what a terminal would show — as an [`Unsupported`] view:
    /// distinct shapes, first seen first, in the form the timeout messages
    /// use (`^[[20h` for `CSI 20 h`), at most 32 retained, with
    /// [`overflow`](Unsupported::overflow) counting the rest. A sequence is
    /// listed by the numbers in it: `CSI 021 m` is `^[[21m`, and one past
    /// 65535 is 65535. An SGR that has a `:` in it, or a colour termlens
    /// writes in another form for its backend, such as `58;5;3`, is listed
    /// with its parameters as the application wrote them, empty
    /// sub-parameters and all.
    ///
    /// Empty for an application that uses only what the emulator renders,
    /// which is what makes it worth asserting: the failure this catches is
    /// the one where a test passes against a plausible-looking wrong screen
    /// because the sequence that would have made it right was dropped. Note
    /// that a `ratatui` 0.30 application resets the underline colour
    /// (`CSI 59 m`) on every frame, so `unsupported()` is `["^[[59m"]`
    /// rather than empty — pin it with `assert_eq!(s.unsupported(),
    /// ["^[[59m"])` instead of `is_empty()`.
    /// Sequences termlens handles itself — the character sets, tab stops,
    /// insert mode, the queries it answers or names, the modes it tracks,
    /// the SGR attributes the shadow parser recovers — are not listed,
    /// since the screen does show their effect. A request to resize the
    /// window (`CSI 8 ; rows ; cols t`) *is* listed: the grid's size is the
    /// test's to set, so the request is recorded rather than honoured.
    ///
    /// An operating system command (`OSC`) is kept to the first 64 bytes of
    /// its content, which hold its number and first parameters, and to its
    /// first sixteen parameters, the most the backend reads, and ends in
    /// `…` where it was cut, so an iTerm2 inline image (`OSC 1337 ;
    /// File=…`) is listed by its number, its first parameters and the start
    /// of its payload, not by the whole payload. Two that agree in what is
    /// kept are one entry.
    ///
    /// So is a `DCS`, `APC`, `PM` or `SOS` string that is no picture and no
    /// question: a tmux passthrough is `^[Ptmux;…`, the older synchronized
    /// update `^[P=1s`. A picture or a question is listed where the string
    /// was cut short, by an ESC that starts another sequence, by CAN or by
    /// SUB, since nothing carried it out then either. Control characters in
    /// one are written out, as `^J`.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", "printf '\\033[20htext'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.contains("text"))?;
    /// let s = t.screen();
    /// assert_eq!(s.unsupported(), ["^[[20h"]);
    /// assert!(s.unsupported().contains("^[[20h"));
    /// assert_eq!(s.unsupported().overflow(), 0);
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own drops such a sequence before termlens sees it.
    // `no_run` for that reason: the doctest suite also runs on Windows. The
    // behaviour is pinned in `tests/unsupported.rs`, which is `ignore`d there.
    #[must_use]
    pub fn unsupported(&self) -> Unsupported<'_> {
        Unsupported {
            retained: &self.state.unsupported,
            overflow: self.state.unsupported_overflow,
        }
    }

    /// Visual bells (`ESC g`) the application requested — a flash rather
    /// than a beep, and a different event from [`bells`](Self::bells), so an
    /// application that flashes on an invalid key is assertable as such.
    #[must_use]
    pub fn visual_bells(&self) -> u64 {
        self.state.visual_bells
    }

    /// Whether the application has the terminal in insert mode (`IRM`,
    /// `CSI 4 h`): a printed character pushes the rest of its row right
    /// rather than overwriting. The same shape of assertion as
    /// [`alternate_screen`](Self::alternate_screen) — "the application set
    /// a mode and left it there" — and cleared by `RIS` and `DECSTR`.
    #[must_use]
    pub fn insert_mode(&self) -> bool {
        self.state.insert_mode
    }

    /// Whether `row` ended in a **soft wrap** — the application wrote past
    /// the right margin and the terminal continued on the next row — rather
    /// than in a line end. The backend's own record; `false` for a row
    /// outside the screen.
    ///
    /// This is the fact [`logical_text`](Self::logical_text) joins rows on.
    /// The backend records a wrap only where the last column held
    /// something, so a wide character that moved to the next row because it
    /// did not fit in an empty last column leaves the row `false`
    /// (`docs/LIMITATIONS.md`).
    #[must_use]
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.state
            .wrapped
            .get(usize::from(row))
            .copied()
            .unwrap_or(false)
    }

    /// The grid as the application wrote it: soft-wrapped rows joined with
    /// nothing, every other row ending in `\n`, trailing whitespace stripped
    /// per logical line — [`text`](Self::text) with the wraps undone, blank
    /// rows above and below the content included as blank lines just as
    /// there.
    ///
    /// A line long enough to wrap is two rows on the grid, and a needle
    /// spanning the wrap is not found by [`contains`](Self::contains) or
    /// [`find`](Self::find), which read the grid row by row. This is the
    /// accessor for that assertion: on a 20-column screen showing
    /// `the quick brown fox` over `jumps`,
    /// `logical_text().contains("brown fox jumps")` is true. It is `str`
    /// matching from here on — byte-exact, no NFC fold — like
    /// [`full_text`](Self::full_text).
    #[must_use]
    pub fn logical_text(&self) -> String {
        let mut out = String::new();
        let mut line = String::new();
        // A leading blank row appends no bytes, so `out.is_empty()` does not
        // mean "no line emitted yet" — it dropped every blank row above the
        // first with content (#377).
        let mut first = true;
        for row in 0..self.rows {
            line.push_str(&self.row_text(row));
            if self.row_wrapped(row) {
                continue;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(line.trim_end());
            line.clear();
        }
        if !line.is_empty() {
            if !first {
                out.push('\n');
            }
            out.push_str(line.trim_end());
        }
        out
    }

    /// The cell at `(row, col)`, or `None` when out of bounds.
    ///
    /// Coordinates are row-first, the opposite of [`size`](Self::size), which
    /// is `(cols, rows)` like the `size: 4x1` header below: 4 columns, 1 row.
    /// On that screen, holding `hi`, `h` sits at `(0, 0)` and `i` at `(0, 1)`:
    ///
    /// ```
    /// use termlens::Screen;
    ///
    /// let screen = Screen::parse("size: 4x1  cursor: 0,0\nhi")?;
    /// assert_eq!(screen.cell(0, 0).map(|c| c.contents()), Some("h"));
    /// assert_eq!(screen.cell(0, 1).map(|c| c.contents()), Some("i"));
    /// // Row 1 does not exist on a one-row screen:
    /// assert!(screen.cell(1, 0).is_none());
    /// # Ok::<(), termlens::Error>(())
    /// ```
    #[must_use]
    pub fn cell(&self, row: u16, col: u16) -> Option<&Cell> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        self.cells
            .get(usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    /// The text of one row, blank cells rendered as spaces, trailing
    /// whitespace **included**.
    ///
    /// Wide characters contribute their character once; their continuation
    /// cell contributes nothing (so the string's *display width* matches the
    /// row, not its `char` count).
    ///
    /// # Panics
    ///
    /// Panics when `row` is outside the screen. Unlike the clamped ranges
    /// accepted by [`rect_text`](Self::rect_text), a single invalid index is
    /// a caller mistake; returning an empty string would make it
    /// indistinguishable from a blank row. Use [`cell`](Self::cell) when an
    /// out-of-bounds result is expected and should be represented by `None`.
    #[must_use]
    #[track_caller]
    pub fn row_text(&self, row: u16) -> String {
        assert!(
            row < self.rows,
            "row_text: row {row} is outside the {}-row screen",
            self.rows
        );
        let mut out = String::with_capacity(usize::from(self.cols));
        for col in 0..self.cols {
            let cell = self.cell(row, col).expect("row and column are in bounds");
            if cell.is_wide_continuation() {
                continue;
            }
            if cell.contents().is_empty() {
                out.push(' ');
            } else {
                out.push_str(cell.contents());
            }
        }
        out
    }

    /// The whole grid as text: one line per row, trailing whitespace
    /// stripped per line, rows joined with `\n`. This is exactly the body of
    /// the [`Display`](fmt::Display) rendering, without the header.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        for row in 0..self.rows {
            if row > 0 {
                out.push('\n');
            }
            let line = self.row_text(row);
            out.push_str(line.trim_end());
        }
        out
    }

    /// Where history row `row` is stored, so a test can tell a history two
    /// snapshots share from two equal copies (#856).
    #[cfg(test)]
    pub(crate) fn history_slot(&self, row: usize) -> *const Arc<str> {
        &self.state.scrollback[row]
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

    /// How many rows have scrolled off the top and are still retained.
    ///
    /// Zero when nothing has scrolled — or when the terminal was built with
    /// [`scrollback(0)`](crate::TerminalBuilder::scrollback). Caps at the
    /// configured length: past that, the oldest rows are dropped, and this
    /// stops growing rather than reporting everything the application ever
    /// wrote.
    #[must_use]
    pub fn scrollback_rows(&self) -> usize {
        self.state.scrollback.len()
    }

    /// The retained history as text: one line per scrolled-off row, oldest
    /// first, trailing whitespace stripped, joined with `\n`.
    ///
    /// Empty when nothing has scrolled. This is the text alone. A terminal
    /// built with
    /// [`scrollback_styles(true)`](crate::TerminalBuilder::scrollback_styles)
    /// keeps the cells of a scrolled row too, and
    /// [`scrollback_cell`](Self::scrollback_cell) gives each with its
    /// [`Style`].
    ///
    /// A line scrolls off the main screen when a line feed or `CSI S`
    /// moves the screen up past it, and also when the application deletes
    /// it from the first row (`CSI H`, `CSI M`), as in xterm. Neither
    /// happens where a scroll region leaves the first row out, or on the
    /// alternate screen.
    ///
    /// Each row keeps the width it was captured at. A
    /// [`resize`](crate::Terminal::resize) does not reflow history, so
    /// after a narrowing resize the rows captured before it are wider than
    /// the rows captured after — see there for why that is the chosen
    /// behaviour.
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

    /// Whether this terminal retains **styles** in history —
    /// [`TerminalBuilder::scrollback_styles`](crate::TerminalBuilder::scrollback_styles)
    /// — so [`scrollback_cell`](Self::scrollback_cell) answers.
    #[must_use]
    pub fn styled_scrollback(&self) -> bool {
        self.state.scrollback_cells.is_some()
    }

    /// The cell at `(row, col)` of the retained history, row 0 the oldest,
    /// or `None` out of range — and `None` for every cell unless the
    /// terminal was built with
    /// [`scrollback_styles(true)`](crate::TerminalBuilder::scrollback_styles).
    ///
    /// This is what keeps the masked-password assertion alive once the line
    /// scrolls: `scrollback_cell(row, col).unwrap().style().conceal` is the
    /// same question [`cell`](Self::cell) answers on the grid. The column is
    /// the one the row was captured at — history is not reflowed, so after a
    /// narrowing resize the rows captured before it are wider than the grid
    /// is now.
    #[must_use]
    pub fn scrollback_cell(&self, row: usize, col: u16) -> Option<&Cell> {
        self.state
            .scrollback_cells
            .as_ref()?
            .get(row)?
            .get(usize::from(col))
    }

    /// Where `needle` is, on the visible screen or in the retained history
    /// — the search that spans both and says which region it found the
    /// needle in, so a wait can be written that does not depend on where a
    /// block currently sits.
    ///
    /// The grid is searched first, with [`find`](Self::find)'s semantics
    /// (NFC on both sides, trailing whitespace trimmed, real columns); then
    /// history, oldest row first, with the same folding. A history column is
    /// a display column of the row **as it was captured**, the one `find`
    /// gave the needle while the row was on screen: history is not
    /// reflowed, so it does not survive a narrowing resize, and it is not a
    /// grid coordinate — nothing here promises one. Multi-row needles are
    /// searched on the grid only.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().size(20, 3)
    /// #     .args(["-c", "printf 'SECRET\na\nb\nc\nd\n'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.scrollback_rows() > 0)?;
    /// use termlens::Location;
    /// match t.screen().locate("SECRET") {
    ///     Some(Location::History { row, col }) => assert_eq!((row, col), (0, 0)),
    ///     other => panic!("scrolled off, so it is in history: {other:?}"),
    /// }
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn locate(&self, needle: &str) -> Option<Location> {
        if let Some((row, col)) = self.find(needle) {
            return Some(Location::Screen { row, col });
        }
        if needle.is_empty() || needle.contains('\n') {
            return None;
        }
        let needle = nfc(needle);
        for (row, line) in self.state.scrollback.iter().enumerate() {
            let folded = nfc(line);
            let Some(byte_off) = folded.find(needle.as_str()) else {
                continue;
            };
            // The columns the grid gave the text before the match (#580),
            // which end at the cell the match starts in: a zero-width
            // character is in the cell of the last one before it that has a
            // width, and `find` reports that cell on the screen (#965).
            let mut before = &folded[..byte_off];
            if needle.starts_with(|c| char_columns(c) == Some(0)) {
                let owner = before.rfind(|c| char_columns(c).is_some_and(|width| width > 0));
                before = &before[..owner.unwrap_or(0)];
            }
            let col = columns(before);
            return Some(Location::History {
                row,
                col: u16::try_from(col).unwrap_or(u16::MAX),
            });
        }
        None
    }

    /// History **and** visible screen, as one text block: the retained
    /// scrolled-off rows followed by [`text`](Self::text).
    ///
    /// This is the accessor for the assertion an author actually writes —
    /// "this block reached the terminal, wherever it currently sits". An
    /// application that commits finished output into scrollback and keeps a
    /// small live region moves content between the two regions as it goes,
    /// so a test that has to know which region to look in is a test that
    /// breaks when the application scrolls one line further.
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

    /// True if `needle` occurs in the rendered text ([`Screen::text`]).
    ///
    /// Because rows are joined with `\n`, multi-line needles match across
    /// consecutive rows (with trailing whitespace stripped per row).
    ///
    /// The **visible screen only** — like every other query on this type.
    /// For content that may already have scrolled off, use
    /// [`full_text`](Self::full_text) (history and screen) or
    /// [`scrollback_text`](Self::scrollback_text) (history alone). This is
    /// the trap in the most-copied line in these docs: a
    /// `wait_until(|s| s.contains("done"))` on text the application printed
    /// and then scrolled away in the same burst can never succeed, and the
    /// screen embedded in the timeout will not show the text either. The
    /// timeout therefore says how many rows have scrolled off whenever any
    /// have, and how many of them are kept
    /// ([`TerminalBuilder::scrollback`](crate::TerminalBuilder::scrollback)).
    ///
    /// The same trap one row lower: a line long enough to **wrap** is two
    /// rows here, and a needle spanning the wrap is not found even though a
    /// reader plainly sees it. [`logical_text`](Self::logical_text) joins
    /// soft-wrapped rows back together, using the wrap record the backend
    /// keeps ([`row_wrapped`](Self::row_wrapped)).
    ///
    /// # Normalization
    ///
    /// Both sides are folded to **NFC** before comparing, so a needle finds
    /// text the application normalized the other way. A terminal draws
    /// `caf\u{e9}` and `cafe\u{301}` identically, and so does the failure
    /// output and the diff — which is what made the mismatch a trap rather
    /// than a limitation. A test author types NFC (that is what editors
    /// produce); text from a filesystem path, a git author name, or macOS
    /// input is frequently NFD.
    ///
    /// Folding is unconditional here and needs no escape hatch, because the
    /// raw form is never taken away: [`text`](Self::text),
    /// [`row_text`](Self::row_text), [`rect_text`](Self::rect_text),
    /// [`cell`](Self::cell) and [`title`](Self::title) all return exactly
    /// the codepoints the application sent, so a test that means to assert
    /// on normalization compares those directly. A snapshot is an
    /// observation; only the search over it is forgiving.
    ///
    /// The match itself is a substring search over the folded text — the
    /// rows of [`text`](Self::text) joined by `\n` — and no more
    /// grapheme-aware than NFC is. Where Unicode has a precomposed
    /// character, the fold makes base and mark one character: on a screen
    /// showing `cafe\u{301}`, `contains("cafe")` is **false**, because it
    /// is compared against `caf\u{e9}`. Most marks have none — U+0353
    /// under `q`, Thai and Devanagari vowel signs, most stacked marks — and
    /// stay a character of their own after the fold, so a needle matches
    /// the base character without its mark: `contains("q")` is **true** on
    /// a screen that shows only `q\u{353}`, and
    /// [`mask_matching`](Self::mask_matching) masks that cell, mark and
    /// all. A multi-row needle meets the same text at a row's end, where
    /// the mark is the row's last character: every line of the needle
    /// before a `\n` must run to the end of its row, so it must include
    /// the mark, and only its last line may stop before one, as a
    /// single-row needle may.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// let s = termlens::Screen::parse("size: 6x2  cursor: 0,0\nq\u{353}\nq\u{353}\n")?;
    /// assert!(s.contains("q"), "the base, under a mark NFC cannot compose");
    /// assert_eq!(s.find_all("q"), [(0, 0), (1, 0)]);
    /// assert!(!s.contains("q\nq"), "row 0 ends with the mark, not `q`");
    /// assert!(s.contains("q\u{353}\nq"));
    ///
    /// let composed = termlens::Screen::parse("size: 6x1  cursor: 0,0\ne\u{301}\n")?;
    /// assert!(!composed.contains("e"), "NFC made it `\u{e9}`");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Text pulled out as a `String` and matched with `str` methods —
    /// `full_text().contains(..)` — is byte-exact, since the comparison is
    /// then `std`'s and not ours.
    ///
    /// Trailing whitespace is trimmed per row first, so the blank padding
    /// past a row's last glyph is never matched — and neither is a trailing
    /// U+00A0 or U+3000 the application drew, which the trim cannot tell
    /// from padding. [`find`](Self::find) trims identically, so the two
    /// never disagree; [`cell`](Self::cell) still reports the character.
    #[must_use]
    pub fn contains(&self, needle: &str) -> bool {
        if self.is_ascii() && needle.is_ascii() {
            return self.text().contains(needle);
        }
        self.nfc_text().contains(&nfc(needle))
    }

    /// Locate the first occurrence of `needle` scanning rows top to bottom;
    /// returns the `(row, col)` of its first character.
    /// Mouse methods such as [`Terminal::drag`](crate::Terminal::drag) take
    /// columns first, so destructure this pair before using it as mouse input.
    ///
    /// The **visible screen only**, like [`contains`](Self::contains): a
    /// needle that has scrolled into history is not found here, however
    /// recently it left. [`full_text`](Self::full_text) spans history and
    /// screen, [`scrollback_text`](Self::scrollback_text) the history alone.
    /// A needle spanning a soft wrap is not found either — a match across a
    /// wrap has no single row and column to report — and
    /// [`logical_text`](Self::logical_text) is the accessor for that.
    ///
    /// Needles containing `\n` match across consecutive rows with exactly
    /// the semantics of [`Screen::contains`] (trailing whitespace stripped
    /// per row): a multi-row needle is found wherever `contains` would be
    /// true. A needle that *begins* with `\n` reports the position of its
    /// first character after those newlines.
    ///
    /// Columns account for double-width characters: a match after a CJK
    /// character reports the real terminal column.
    ///
    /// Matching folds both sides to NFC, exactly as
    /// [`contains`](Self::contains) does and for the same reasons — a needle
    /// is found here precisely when `contains` is true. The reported column
    /// is the real one: folding happens per cell, so the byte-to-column map
    /// stays exact even where a composition shortened the text.
    ///
    /// It is the same substring search, with the same result for a mark
    /// NFC cannot compose: on a row reading `q\u{353}`, `find("q")` is that
    /// cell, though the cell shows `q` with a mark under it, while a
    /// multi-row needle has to include the mark on any row it runs to the
    /// end of, so on two such rows `find("q\nq")` is `None` and
    /// `find("q\u{353}\nq")` is `(0, 0)`. [`contains`](Self::contains) has
    /// the example.
    ///
    /// Trailing whitespace is trimmed per row before either searches, so
    /// the blank padding past a row's last glyph is never matched: on a
    /// row reading `Total:`, `find("Total: ")` is `None`, as `contains`
    /// says. The same trim treats a trailing U+00A0 or U+3000 the
    /// application genuinely drew as padding — a decision, so that the two
    /// searches agree; [`cell`](Self::cell) still reports the character.
    #[must_use]
    pub fn find(&self, needle: &str) -> Option<(u16, u16)> {
        let mut first = None;
        self.for_each_match(
            needle,
            |_, _| true,
            |at| {
                first = Some(at);
                false
            },
        );
        first
    }

    /// Every occurrence of `needle`, in reading order — the `(row, col)` of
    /// each match's first character. Matching is identical to
    /// [`find`](Self::find), which is the first element of this same scan:
    /// NFC on both sides, trailing whitespace trimmed per row, real columns
    /// across double-width characters, the visible screen only.
    ///
    /// Two decisions, written down so they need not be discovered:
    ///
    /// - **Matches do not overlap.** `find_all("aa")` on a row reading
    ///   `aaaa` is two matches, not three — each match advances past its
    ///   own end, as `str::matches` does.
    /// - **Multi-row needles are supported**, with exactly the semantics of
    ///   `find`: a needle containing `\n` matches across consecutive rows,
    ///   and those matches do not overlap either. The scan resumes on the
    ///   row a match ended on, where the next match may start only in a
    ///   column after the last cell the previous one used there — grid
    ///   columns, so a wide character is used in both of its. On four rows
    ///   reading `a`, `find_all("a\na")` is `(0, 0)` and `(2, 0)`; on rows
    ///   reading `xxxa`, `axxxa` and `axxx` it is `(0, 3)` and `(1, 4)`,
    ///   which share row 1 but no cell.
    ///
    /// A `Vec` rather than an iterator: a screen holds at most a few
    /// thousand cells, so allocation is not the concern, and a `Vec` is what
    /// `.len()` — "this warning appears exactly once" — and indexing —
    /// "click the second item" — want. There is deliberately no count
    /// method; `find_all(x).len()` reads fine and one scan is easier to keep
    /// honest than two.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf 'item\nitem\nitem'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.find_all("item").len() == 3)?;
    /// let s = t.screen();
    /// assert_eq!(s.find_all("item"), [(0, 0), (1, 0), (2, 0)]);
    /// let (row, col) = s.find_all("item")[1];   // the second one, for a click
    /// # assert_eq!((row, col), (1, 0));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn find_all(&self, needle: &str) -> Vec<(u16, u16)> {
        let mut all = Vec::new();
        self.for_each_match(
            needle,
            |_, _| true,
            |at| {
                all.push(at);
                true
            },
        );
        all
    }

    /// Every occurrence of `needle` whose cells all satisfy `style`, in
    /// reading order — the `(row, col)` of each match's first character,
    /// as [`find_all`](Self::find_all) reports it. "Which `beta` is the
    /// selected one?" is the question this answers, where `find_all` sees
    /// two of the same text and [`find_by`](Self::find_by) one cell with
    /// none:
    ///
    /// ```
    /// use termlens::{Color, Screen};
    ///
    /// // `beta` selected (reversed) in a list, and again, cyan, in a pane.
    /// let s = Screen::parse(
    ///     "size: 20x2  cursor: 0,0\n  alpha\n> beta    beta\n\nstyles:\n1: 0-5 reverse; 10-13 fg=6",
    /// )?;
    /// assert_eq!(s.find_all("beta"), [(1, 2), (1, 10)]);
    /// assert_eq!(s.find_all_styled("beta", |c| c.style().reverse), [(1, 2)]);
    /// assert_eq!(s.find_all_styled("beta", |c| c.style().fg == Color::Indexed(6)), [(1, 10)]);
    /// # Ok::<(), termlens::Error>(())
    /// ```
    ///
    /// Matching is `find_all`'s: NFC on both sides, a substring of each
    /// row with trailing whitespace trimmed, real columns across
    /// double-width characters, multi-row needles as `contains` reads them,
    /// the visible screen only. `style` is asked about each cell the match
    /// covers, the cell holding a character with all its marks, and a wide
    /// character is judged by the cell that holds it: its second column
    /// goes with it. One cell `style` refuses and the occurrence is not a
    /// match — so a needle drawn half bold is not found by
    /// `|c| c.style().bold` — while one spanning two styles that both pass,
    /// say red then green under `|c| c.style().fg != Color::Default`, is.
    ///
    /// Matches do not overlap, as in `find_all`, and only matches use up
    /// cells. On a row reading `aaa`, the first `a` plain and the other two
    /// reversed, `find_all("aa")` is `(0, 0)` alone, and
    /// `find_all_styled("aa", |c| c.style().reverse)` is `(0, 1)`: the
    /// plain occurrence covering it is no match here, so it hides nothing.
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
            |at| {
                all.push(at);
                true
            },
        );
        all
    }

    /// The runs of cells satisfying `style`, row by row: each stretch of a
    /// row whose cells all pass, as long as it goes, with its columns and
    /// its text — "which row is selected?", "what does the error colour
    /// cover?":
    ///
    /// ```
    /// use termlens::Screen;
    ///
    /// let s = Screen::parse(
    ///     "size: 12x3  cursor: 0,0\n  alpha\n> beta\n  gamma\n\nstyles:\n1: 0-11 reverse",
    /// )?;
    /// let selected = s.runs_where(|c| c.style().reverse);
    /// assert_eq!(selected.len(), 1, "one highlighted row");
    /// assert_eq!((selected[0].row, selected[0].text.as_str()), (1, "> beta"));
    /// assert_eq!(selected[0].cols, 0..12, "the highlight spans the row");
    /// # Ok::<(), termlens::Error>(())
    /// ```
    ///
    /// In reading order, top to bottom and left to right; a run never
    /// spans rows. `style` is asked about every cell, blanks included, and
    /// a wide character is judged by the cell that holds it, its second
    /// column going with it, so a run covers a wide character whole or not
    /// at all — [`find_all_styled`](Self::find_all_styled) judges the cells
    /// of a match the same way. [`Run`] says how its text is read; for one
    /// cell rather than a stretch, [`find_by`](Self::find_by).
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

    /// The one scan behind [`find`](Self::find), [`find_all`](Self::find_all)
    /// and [`find_all_styled`](Self::find_all_styled): every non-overlapping
    /// match of `needle` in reading order, handed to `visit` until it
    /// returns `false`. One implementation, so they can never disagree about
    /// what matches — `find`'s rustdoc promises it agrees with `contains`,
    /// and a second scan would be a second thing to keep in agreement.
    ///
    /// `takes(row, col)` says whether the cell there may be part of a
    /// match. An occurrence covering a cell it refuses is not a match and
    /// uses up nothing, so the scan looks again one character on; for
    /// `find` and `find_all` it takes every cell, and the scan is
    /// `str::match_indices`'s.
    fn for_each_match(
        &self,
        needle: &str,
        mut takes: impl FnMut(u16, u16) -> bool,
        mut visit: impl FnMut((u16, u16)) -> bool,
    ) {
        if needle.is_empty() {
            visit((0, 0));
            return;
        }
        let needle = &nfc(needle);
        if !needle.contains('\n') {
            for row in 0..self.rows {
                let (text, cols) = self.searchable_row(row);
                // Search the row as `contains` sees it — trailing whitespace
                // trimmed — not the grid padded out to `cols`. The trimmed
                // string is a prefix, so the byte-to-column map is unchanged
                // and an interior space still matches (#212).
                let hay = text.trim_end();
                let mut from = 0;
                while let Some(found) = hay[from..].find(needle.as_str()) {
                    let start = from + found;
                    let end = start + needle.len();
                    if !(start..end).all(|byte| cols.get(byte).is_some_and(|&c| takes(row, c))) {
                        from = start + hay[start..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                    let Some(&col) = cols.get(start) else {
                        return;
                    };
                    if !visit((row, col)) {
                        return;
                    }
                    from = end;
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
        let rows = self.searchable_rows();
        let accepts = |row: u16| {
            multirow_spans(&rows, &segments, row)
                .into_iter()
                .all(|(at, mut bytes)| {
                    let cols = &rows[usize::from(at)].1;
                    bytes.all(|byte| cols.get(byte).is_some_and(|&c| takes(at, c)))
                })
        };
        self.for_each_multirow_match(&rows, &segments, accepts, |row| {
            let (first_line, cols) = &rows[usize::from(row)];
            let first = first_line.trim_end();
            // The needle's first character: on this row for a non-empty
            // first segment, else the first character after the leading
            // newlines (start of a following row).
            let at = match segments.iter().position(|s| !s.is_empty()) {
                Some(0) => {
                    let byte_off = first.len() - segments[0].len();
                    match cols.get(byte_off) {
                        Some(&col) => (row, col),
                        None => return false,
                    }
                }
                Some(k) => match u16::try_from(k) {
                    Ok(k) => (row + k, 0),
                    Err(_) => return false,
                },
                None => (row + extra, 0),
            };
            visit(at)
        });
    }

    /// Every non-overlapping multi-row match of `segments`, reported as the
    /// row its **first** segment sits on. The shape such a needle has to
    /// have: the first segment ends a row (after the trailing-whitespace
    /// trim), the middle segments are whole rows, the last starts one.
    ///
    /// Non-overlapping in cells. After a match the scan resumes on the row
    /// it ended on, not below it — that row's last-segment cells are spent
    /// and the rest of it is not — and a match starting there is taken only
    /// when its first segment begins in a column after the last cell the
    /// previous match used (#670). On `xxxa`, `axxxa`, `axxx`, `"a\na"` is
    /// found at rows 0 and 1, sharing row 1 and no cell.
    ///
    /// One engine, two callers — [`find_all`](Self::find_all) and
    /// [`mask_matching`](Self::mask_matching) — so they cannot disagree
    /// about what matched, which is exactly how a mask came to leave a
    /// needle `find_all` reported (#300).
    ///
    /// `rows` is [`searchable_rows`](Self::searchable_rows), built once per
    /// call and shared with the caller, which needs the column maps. Each
    /// row used to be rebuilt for every candidate start row it was compared
    /// from, so the cost grew with the needle's height times the screen's
    /// (#647). The whole rows in the middle of the needle are found with
    /// one KMP pass over the rows, each row a symbol, so a tall needle over
    /// rows that nearly match costs a pass rather than a comparison per row
    /// per candidate.
    fn for_each_multirow_match(
        &self,
        rows: &[(String, Vec<u16>)],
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
        let lines: Vec<&str> = rows.iter().map(|(text, _)| text.trim_end()).collect();
        let (first, last) = (segments[0], segments[usize::from(extra)]);
        let middle = whole_rows_at(&lines, &segments[1..usize::from(extra)]);
        // The row the previous match ended on, and the column of the last
        // cell its last segment used there. Columns come from the row's own
        // map (`searchable_row`), where every byte of a cell — a wide
        // character's, a mark's — maps to the cell's column, so "the same
        // cell" is a comparison of two columns and never of bytes or chars.
        let mut spent: Option<(u16, u16)> = None;
        let mut row = 0;
        while row < last_start {
            let at = usize::from(row);
            let matched = lines[at].ends_with(first) // first segment: suffix
                && middle[at + 1] // middle segments: whole rows
                && lines[at + usize::from(extra)].starts_with(last); // last: prefix

            // On the previous match's last row, a match may start only to
            // the right of the last cell that match used: its first segment
            // ends the row and the previous last segment starts it, so they
            // share a cell exactly when the first begins at or before that
            // column (#670). An empty segment uses no cell on the row, and
            // shares none.
            let shares_a_cell = matched
                && !first.is_empty()
                && spent.is_some_and(|(spent_row, spent_col)| {
                    spent_row == row && rows[at].1[lines[at].len() - first.len()] <= spent_col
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
            spent = (!last.is_empty()).then(|| (row, rows[usize::from(row)].1[last.len() - 1]));
        }
    }

    /// A copy of this screen with every cell in the rectangle blanked —
    /// the given columns of the given rows, the same range arguments and
    /// clamping as [`rect_text`](Self::rect_text), **columns first**.
    ///
    /// # Masks change contents and nothing else
    ///
    /// Mask the grid, not the text, because width is meaning in a terminal.
    /// A snapshot of a screen with a clock in the title bar fails on every
    /// run, and a text filter over the rendering — insta's — turns an
    /// eight-column `12:34:56` into a six-column `[time]` and moves every
    /// cell after it, while the `styles:` block still names the original
    /// columns. These three methods replace cell *contents* and keep the
    /// size, the cursor, every style and the wide-character structure, so
    /// the masked screen is an ordinary [`Screen`]: it snapshots, `find`s
    /// and compares like any other, and a colour regression stays visible
    /// through the redaction. A masked cell renders as its fill.
    ///
    /// # Panics
    ///
    /// If either range runs backwards, as [`rect_text`](Self::rect_text)
    /// does and for the same reason.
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

    /// A copy of this screen with the cells covered by every match of
    /// `pattern` — a literal, matched the way [`find_all`](Self::find_all)
    /// matches — replaced by `fill`, one per column, so an eight-column
    /// time stays eight columns of `▒`. A wide character under a match
    /// becomes two fill cells — one, if it is a stranded character an old
    /// file holds without its second column. See
    /// [`mask_rect`](Self::mask_rect) for what a mask keeps.
    ///
    /// With the `regex` feature, `mask_matches` takes a pattern instead; the
    /// two share one engine.
    ///
    /// Mask a clock so a snapshot stops changing on every run. The masked
    /// time keeps its eight columns, so nothing after it moves:
    ///
    /// ```
    /// use termlens::Screen;
    ///
    /// let screen = Screen::parse("size: 20x1  cursor: 0,0\nBuild 12:34:56 ok")?;
    /// let masked = screen.mask_matching("12:34:56", '#');
    /// assert_eq!(masked.text(), "Build ######## ok");
    /// assert_eq!(masked.size(), screen.size());
    /// # Ok::<(), termlens::Error>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If `fill` is not one column wide: a wide fill would change the
    /// row's width, which is the one thing a mask exists not to do.
    #[must_use]
    #[track_caller]
    pub fn mask_matching(&self, pattern: &str, fill: char) -> Screen {
        let pattern = nfc(pattern);
        if pattern.contains('\n') {
            // A needle that spans rows is matched by the engine `find_all`
            // uses. The per-row scan below is handed one row at a time and
            // never sees a newline, so it matched nothing and masked
            // nothing — while `find_all` reported the hit (#300).
            return self.masked_multiline(&pattern, fill);
        }
        self.masked_spans(
            |hay| {
                hay.match_indices(pattern.as_str())
                    .map(|(start, _)| (start, start + pattern.len()))
                    .collect()
            },
            fill,
        )
    }

    /// The multi-row half of [`mask_matching`](Self::mask_matching): every
    /// cell a row-spanning needle covers. `needle` is already folded.
    #[track_caller]
    fn masked_multiline(&self, needle: &str, fill: char) -> Screen {
        let segments: Vec<&str> = needle.split('\n').collect();
        let width = usize::from(self.cols);
        let mut hits = vec![false; self.cells.len()];
        let rows = self.searchable_rows();
        self.for_each_multirow_match(
            &rows,
            &segments,
            |_| true,
            |row| {
                for (at, bytes) in multirow_spans(&rows, &segments, row) {
                    let cols = &rows[usize::from(at)].1;
                    for byte in bytes {
                        if let Some(&col) = cols.get(byte) {
                            hits[usize::from(at) * width + usize::from(col)] = true;
                        }
                    }
                }
                true
            },
        );
        self.apply_mask(hits, Some(fill))
    }

    /// A copy of this screen with every cell for which `predicate` holds
    /// blanked — everything dim, say, or everything in a given colour. See
    /// [`mask_rect`](Self::mask_rect) for what a mask keeps.
    #[must_use]
    pub fn mask_cells(&self, mut predicate: impl FnMut(&Cell) -> bool) -> Screen {
        self.masked(|_, _, cell| predicate(cell), None)
    }

    /// The masks' shared core: `hit(row, col, cell)` decides, `fill` is the
    /// replacement (`None` for a blank cell).
    fn masked(&self, mut hit: impl FnMut(u16, u16, &Cell) -> bool, fill: Option<char>) -> Screen {
        let width = usize::from(self.cols);
        let hits: Vec<bool> = self
            .cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let row = u16::try_from(i / width).unwrap_or(u16::MAX);
                let col = u16::try_from(i % width).unwrap_or(u16::MAX);
                hit(row, col, cell)
            })
            .collect();
        self.apply_mask(hits, fill)
    }

    /// Mask by byte ranges of each row's searchable text — what a literal
    /// or a pattern match produces — mapped back to columns through the
    /// same map `find` reports columns with.
    #[track_caller]
    fn masked_spans(
        &self,
        mut spans: impl FnMut(&str) -> Vec<(usize, usize)>,
        fill: char,
    ) -> Screen {
        let width = usize::from(self.cols);
        let mut hits = vec![false; self.cells.len()];
        for row in 0..self.rows {
            let (text, cols) = self.searchable_row(row);
            for (start, end) in spans(text.trim_end()) {
                for byte in start..end {
                    if let Some(&col) = cols.get(byte) {
                        hits[usize::from(row) * width + usize::from(col)] = true;
                    }
                }
            }
        }
        self.apply_mask(hits, Some(fill))
    }

    /// Whether the cell at `(row, col)` is a stranded wide character: wide,
    /// with no second column after it. vt100 0.16, behind every release up
    /// to 0.11.6, narrowed a row by cutting it, so files those releases
    /// wrote can hold one at the edge or, redrawn after, before other text
    /// (DESIGN §3). It is one column on the grid and two in any font that
    /// draws its glyph.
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
        // and earlier wrote (DESIGN §3) — has one column, and the cell
        // after it is a character of its own, never masked for it (#780).
        let width = usize::from(self.cols);
        for i in 0..hits.len() {
            if !hits[i] {
                continue;
            }
            if self.cells[i].is_wide()
                && (i + 1) % width != 0
                && self
                    .cells
                    .get(i + 1)
                    .is_some_and(Cell::is_wide_continuation)
            {
                hits[i + 1] = true;
            }
            if self.cells[i].is_wide_continuation() && i % width != 0 {
                hits[i - 1] = true;
            }
        }
        let contents = fill.map_or_else(String::new, String::from);
        let cells: Vec<Cell> = self
            .cells
            .iter()
            .zip(&hits)
            .map(|(cell, &hit)| {
                if hit {
                    Cell::new(contents.clone(), *cell.style(), false, false)
                } else {
                    cell.clone()
                }
            })
            .collect();
        Screen {
            cols: self.cols,
            rows: self.rows,
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            cursor_visible: self.cursor_visible,
            cells: cells.into(),
            state: Arc::clone(&self.state),
        }
    }

    /// The text within a rectangle: the given columns of the given rows,
    /// one line per row, trailing whitespace stripped per line (the same
    /// rule as [`Screen::text`]). Ranges take any range expression and are
    /// clamped to the screen:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", "printf 'left | right'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.contains("right"))?;
    /// let s = t.screen();
    /// let right_pane = s.rect_text(7.., ..);   // columns 7 → end, all rows
    /// assert!(right_pane.contains("right"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    ///
    /// Cells contribute as in [`Screen::row_text`]: blanks render as
    /// spaces, and a wide character contributes where its leading cell
    /// sits — even when the rectangle cuts it in half.
    ///
    /// # Panics
    ///
    /// If either range runs backwards (`3..0`). Note the argument order:
    /// **columns first**, like every API here that speaks of terminal
    /// geometry or a mouse position —
    /// [`TerminalBuilder::size`](crate::TerminalBuilder::size),
    /// [`Terminal::resize`](crate::Terminal::resize),
    /// [`Terminal::click`](crate::Terminal::click) and its `click_with`,
    /// `drag`, `scroll` and `scroll_with` siblings, and [`size`](Self::size).
    /// Everything that addresses a cell in the grid is row-first:
    /// [`cell`](Self::cell), [`row_text`](Self::row_text), and the
    /// `(row, col)` that [`find`](Self::find), [`find_by`](Self::find_by)
    /// and [`cursor`](Self::cursor) return. Swapping the two is therefore
    /// the mistake to expect, and a swap can invert a range.
    ///
    /// A panic rather than an error, deliberately, and for the same reason
    /// `&slice[3..0]` panics: a backwards range is not a fact about the
    /// terminal discovered at runtime, it is a mistake in the calling
    /// source. Returned quietly it read as `""` — "this pane is empty",
    /// a perfectly plausible assertion outcome — so a mis-ordered call
    /// passed for the wrong reason and kept passing. Clippy's
    /// `reversed_empty_ranges` already refuses a written-out `3..0`; this
    /// covers the computed bounds it cannot see. Out-of-*range* bounds are
    /// different and stay clamped: asking for more screen than exists is a
    /// reasonable thing to do. That includes an open end: `split..` runs to
    /// the edge wherever it is, so once the terminal is narrowed below
    /// `split` it reads an empty column range rather than panicking (#644).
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

    /// The first cell satisfying `predicate` (scanning rows top to bottom,
    /// columns left to right), as `(row, col)`.
    ///
    /// This is the tool for "where did the highlight go":
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf 'a \033[7mchoice\033[0m'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.contains("choice"))?;
    /// let s = t.screen();
    /// assert_eq!(s.find_by(|c| c.style().reverse), Some((0, 2)));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    ///
    /// Every cell is scanned, including blanks and wide-character
    /// continuation cells (they carry their character's style).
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

    /// True when every cell holds only ASCII, so normalization is the
    /// identity and `contains` can search [`text`](Self::text) as it is.
    /// This is the shape of virtually every screen, which is what keeps
    /// `contains` — evaluated on every wait wake-up — as cheap as it was.
    ///
    /// A pass over every cell, so it is asked once per query and never per
    /// row: asked per row it made every search quadratic in the size of the
    /// screen, three seconds for one `find` on 1000x1000 (#584).
    fn is_ascii(&self) -> bool {
        self.cells.iter().all(|c| c.contents().is_ascii())
    }

    /// The whole grid in searchable form: rows joined with `\n`, trailing
    /// whitespace stripped per row, each row folded the same way
    /// [`searchable_row`](Self::searchable_row) folds it — so `contains` and
    /// `find` can never disagree about what matches.
    fn nfc_text(&self) -> String {
        let mut out = String::new();
        for row in 0..self.rows {
            if row > 0 {
                out.push('\n');
            }
            let (line, _) = self.searchable_row(row);
            out.push_str(line.trim_end());
        }
        out
    }

    /// One row in searchable form, plus the column that produced each byte.
    ///
    /// Folding is **per cell**, not over the joined string, and that is the
    /// load-bearing detail: a cell holds a base character together with its
    /// combining marks (vt100 appends them to the cell being written), so
    /// folding cell by cell composes exactly what the terminal draws in one
    /// cell and can never compose across a cell boundary. It also keeps the
    /// byte-to-column map exact, which is what [`find`](Self::find) reports.
    ///
    /// Whether to normalize at all is decided per cell for the same reason
    /// it is cheap there: an ASCII cell is NFC already. Deciding it for the
    /// whole screen, a pass over every cell, on each row visited is what
    /// made every search quadratic (#584).
    fn searchable_row(&self, row: u16) -> (String, Vec<u16>) {
        #[cfg(test)]
        search_work::tick();
        let mut text = String::with_capacity(usize::from(self.cols));
        let mut cols = Vec::with_capacity(usize::from(self.cols));
        for col in 0..self.cols {
            let Some(cell) = self.cell(row, col) else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let before = text.len();
            if cell.contents().is_empty() {
                text.push(' ');
            } else {
                push_nfc(&mut text, cell.contents());
            }
            cols.resize(text.len(), col);
            debug_assert!(text.len() > before || cell.is_wide_continuation());
        }
        // One extra entry, so an empty match at the very end of the row maps
        // to the column a character printed next would start at, one past
        // the last cell the text covers, instead of falling off the map.
        cols.push(self.cols);
        (text, cols)
    }

    /// Every row's [`searchable_row`](Self::searchable_row), top to bottom:
    /// built once for a multi-row search, which reads each row from many
    /// candidate starts (#647).
    fn searchable_rows(&self) -> Vec<(String, Vec<u16>)> {
        (0..self.rows).map(|row| self.searchable_row(row)).collect()
    }

    /// This screen rendered **with its styles**: the normal
    /// [`Display`](fmt::Display) output followed by a `styles:` block
    /// listing every non-default span (format specified in
    /// `docs/DESIGN.md` §3). Style-only regressions — a highlight moving
    /// to another row, a color changing — become visible snapshot diffs:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let t = termlens::Terminal::builder().spawn("true")?;
    /// insta::assert_snapshot!(t.screen().with_styles());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Plain snapshots stay text-only; this is the opt-in.
    #[must_use]
    pub fn with_styles(&self) -> ScreenWithStyles<'_> {
        ScreenWithStyles { screen: self }
    }
}

/// Pattern matching over the rows of the screen (feature `regex`).
///
/// The crate's position — assert on the rendered screen, not the byte
/// stream — is not weakened by matching a pattern against a *row of that
/// screen*: the match still lands on cells with coordinates. Matching is
/// per row over the row's text as [`contains`](Self::contains) sees it —
/// NFC-folded, trailing whitespace trimmed — so a pattern never spans rows
/// (a terminal has no row boundary a user reads across), and the column
/// reported is a cell column, mapped back through wide characters exactly
/// as [`find`](Self::find) does.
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
    /// The first match of `re` in reading order: `(row, col, matched text)`,
    /// the column being that of the match's first character.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder()
    /// #     .args(["-c", r"printf 'myapp v1.42.0 ready'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.contains("ready"))?;
    /// let version = regex::Regex::new(r"v\d+\.\d+\.\d+").unwrap();
    /// let (row, col, text) = t.screen().find_match(&version).expect("a version");
    /// assert_eq!((row, col, text.as_str()), (0, 6, "v1.42.0"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn find_match(&self, re: &regex::Regex) -> Option<(u16, u16, String)> {
        let mut first = None;
        self.for_each_regex_match(re, |m| {
            first = Some(m);
            false
        });
        first
    }

    /// Every match of `re`, in reading order, non-overlapping within a row
    /// as [`regex::Regex::find_iter`] is: `(row, col, matched text)` each.
    #[must_use]
    pub fn find_all_matches(&self, re: &regex::Regex) -> Vec<(u16, u16, String)> {
        let mut all = Vec::new();
        self.for_each_regex_match(re, |m| {
            all.push(m);
            true
        });
        all
    }

    /// True if some row matches `re` — the pattern-shaped
    /// [`contains`](Self::contains), and what
    /// [`Terminal::wait_until_matches`](crate::Terminal::wait_until_matches)
    /// waits on.
    #[must_use]
    pub fn matches(&self, re: &regex::Regex) -> bool {
        self.find_match(re).is_some()
    }

    /// [`mask_matching`](Self::mask_matching) with a pattern: the cells
    /// covered by every match of `re` in every row become `fill`, one per
    /// column, so a `\d{2}:\d{2}:\d{2}` clock stays eight columns wide.
    ///
    /// # Panics
    ///
    /// If `fill` is not one column wide, as `mask_matching` does.
    #[must_use]
    #[track_caller]
    pub fn mask_matches(&self, re: &regex::Regex, fill: char) -> Screen {
        let re = nfc_regex(re);
        self.masked_spans(
            |hay| re.find_iter(hay).map(|m| (m.start(), m.end())).collect(),
            fill,
        )
    }

    fn for_each_regex_match(
        &self,
        re: &regex::Regex,
        mut visit: impl FnMut((u16, u16, String)) -> bool,
    ) {
        let re = nfc_regex(re);
        for row in 0..self.rows {
            let (text, cols) = self.searchable_row(row);
            for m in re.find_iter(text.trim_end()) {
                let Some(&col) = cols.get(m.start()) else {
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

/// `s` folded to NFC, the form a needle and the screen are compared in.
fn nfc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_nfc(&mut out, s);
    out
}

/// Append `s` folded to NFC. ASCII is NFC already — no ASCII character
/// decomposes, or composes with the one after it — so it is copied, and
/// that is the shape of virtually every cell and every needle.
fn push_nfc(out: &mut String, s: &str) {
    if s.is_ascii() {
        out.push_str(s);
    } else {
        out.extend(s.nfc());
    }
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
/// rows with the byte span of that row's searchable text, top to bottom:
/// the shape [`Screen::for_each_multirow_match`] matches, where the first
/// segment ends its row, the last starts one and the rest are whole rows.
/// One description of it, for the mask that blanks a match and the search
/// that asks a predicate about one, so the two cover the same cells.
fn multirow_spans(
    rows: &[(String, Vec<u16>)],
    segments: &[&str],
    row: u16,
) -> Vec<(u16, Range<usize>)> {
    let last = segments.len().saturating_sub(1);
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            // The matcher took this match only where all its rows exist,
            // so `row + index` is a row of the screen.
            let at = row + index as u16;
            let line = rows[usize::from(at)].0.trim_end();
            let bytes = if index == 0 {
                line.len().saturating_sub(segment.len())..line.len()
            } else if index == last {
                0..segment.len()
            } else {
                0..line.len()
            };
            (at, bytes)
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

    /// Fixed-order tokens for the `styles:` block (see `docs/DESIGN.md` §3).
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
        for row in 0..screen.rows() {
            let mut spans: Vec<String> = Vec::new();
            let mut run: Option<(u16, u16, Style)> = None;
            for col in 0..screen.cols() {
                let style = screen
                    .cell(row, col)
                    .map_or_else(Style::default, |cell| *cell.style());
                match &mut run {
                    Some((_, end, current)) if *current == style => *end = col,
                    _ => {
                        if let Some(span) = flush(run.take()) {
                            spans.push(span);
                        }
                        run = Some((col, col, style));
                    }
                }
            }
            if let Some(span) = flush(run) {
                spans.push(span);
            }
            if !spans.is_empty() {
                any = true;
                write!(f, "\n{row}: {}", spans.join("; "))?;
            }
        }
        if !any {
            write!(f, "\n(none)")?;
        }
        return Ok(());

        /// Render one run, or `None` for default-styled runs (absence
        /// means default).
        fn flush(run: Option<(u16, u16, Style)>) -> Option<String> {
            let (start, end, style) = run?;
            if style.is_default() {
                return None;
            }
            let range = if start == end {
                format!("{start}")
            } else {
                format!("{start}-{end}")
            };
            Some(format!("{range} {}", style.tokens()))
        }
    }
}

impl fmt::Debug for Screen {
    /// Deliberately compact: the header plus the rendered text, as
    /// [`Display`](fmt::Display) writes them, inside `Screen(…)`. The
    /// derived alternative — thousands of [`Cell`]s on one line — would be
    /// unreadable, and long enough that CI log pipelines drop the line
    /// entirely. Use [`Screen::cell`] to inspect individual cells.
    ///
    /// The text has lines of its own, so that it can be copied out of a log
    /// into `termlens render`: a `)` behind the last row was read as part of
    /// it (#1001).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Screen(\n{self}\n)")
    }
}

impl fmt::Display for Screen {
    /// The snapshot text format: `size: <cols>x<rows>  cursor: <row>,<col>`
    /// (or `cursor: hidden`), then the grid verbatim, one terminal row per
    /// line with trailing whitespace stripped.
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

    /// A mark with none stays its own character after the fold, and the
    /// search is a substring search, so the bare base matches under it
    /// (#726). Pinned as documented on `contains` and `find`, not as a
    /// promise of grapheme matching: a row's end is where the two shapes
    /// of needle part, since a multi-row needle must run to the end of
    /// every row but its last.
    #[test]
    fn a_mark_with_no_precomposed_form_does_not_stop_its_base_matching() {
        let s = screen(6, 2, &["q\u{353}", "q\u{353}"]);
        assert!(s.contains("q"));
        assert_eq!(s.find_all("q"), [(0, 0), (1, 0)]);
        let masked = s.mask_matching("q", '*');
        assert_eq!(
            masked.cell(0, 0).map(Cell::contents),
            Some("*"),
            "mark and all"
        );
        assert!(!s.contains("q\nq"));
        assert_eq!(s.find("q\nq"), None);
        assert_eq!(s.find("q\u{353}\nq"), Some((0, 0)));
        let shifted = screen(6, 2, &["xq\u{353}", "q\u{353}x"]);
        assert!(shifted.find_all("q\nq").is_empty());
        assert_eq!(shifted.find_all("q\u{353}\nq"), [(0, 1)]);
        // Thai: the vowel sign U+0E34 has no composed form with U+0E01.
        let thai = screen(6, 1, &["\u{e01}\u{e34}\u{e19}"]);
        assert!(thai.contains("\u{e01}"));
        assert!(
            !thai.contains("\u{e01}\u{e19}"),
            "the sign is still between"
        );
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
