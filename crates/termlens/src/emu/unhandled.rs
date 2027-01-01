//! What the backend could not render, kept so a screen can say so.
//!
//! `vt100` calls a [`Callbacks`] method for every escape sequence outside
//! its dispatch table, and termlens used to install the no-op set and throw
//! the list away — so an application that asked for something the emulator
//! does not implement got a plausible-looking wrong grid and nothing
//! anywhere said why (#266). This is the collection half: distinct shapes,
//! first seen first, bounded with an overflow count, rendered the way the
//! unanswered-query record renders a sequence (`^[[?5h`), and read back by
//! every snapshot through [`Screen::unsupported`](crate::Screen::unsupported).
//!
//! Not everything vt100 declines is unsupported. The sequence tracker
//! (`emu/seq.rs`) handles a set of them before or beside the backend — the
//! character sets, tab stops, insert mode, DECSTR, DECSCUSR, the modes it
//! tracks, every query the responder answers or names — and those still
//! reach vt100's callbacks, because the bytes are fed through. They are
//! filtered here by shape, so the list means what its name says: sequences
//! **termlens** did not honour. A query the responder answers or names is
//! also filtered on the tracker's word, which the emulator passes on just
//! before vt100 dispatches it, since vte can read a query in a shape the
//! tracker does not (#763); and the same way the tracker supplies the
//! intermediates of a CSI vt100 reports without them (#764) and which of
//! its parameters were left empty, which vte reports as 0 (#827), and says
//! which `OSC` set an icon name (#760).
//!
//! Nor is a sequence unsupported that asks for what there is anyway. It
//! switches something off, or back to its default, that nothing in termlens
//! switches on: `CSI ? 3 l` asks for 80 columns where nobody has asked for 132.
//! The screen and the keys are the same then in a terminal that has it. What
//! switches such a thing *on* is listed.
//!
//! And vt100 has no callback at all for a DCS, APC, PM or SOS string, so
//! one that nothing carried out is listed on the tracker's word alone
//! (#934).
//!
//! The same callback set counts the rows vt100 drops off the front of the
//! main screen's history, which is the one thing its history cannot tell
//! afterwards: at the retention bound the length stops changing (#671).

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::vt::Callbacks;

/// Distinct shapes kept before the record only counts.
pub(super) const MAX_UNSUPPORTED: usize = 32;

/// Distinct shapes past [`MAX_UNSUPPORTED`] the record remembers by hash,
/// so the overflow counts each of them once however often it is reported
/// (#828). Past this many, a shape it does not remember counts each time.
pub(super) const MAX_OVERFLOW_TRACKED: usize = 256;

/// Bytes of a string's content an entry keeps: enough for an OSC's command
/// number and its first parameters, which is what names the sequence, and
/// an entry ends in `…` where it was cut.
///
/// The content is the application's, and the list kept every unhandled
/// OSC whole — an iTerm2 inline image (`OSC 1337 ; File=… : <base64>`) is
/// one, so its whole payload, up to the 64 KiB the tracker lets through,
/// sat in every snapshot's list, once per distinct image up to 32 (#695).
/// A DCS, APC, PM or SOS string, which the tracker hands over since vt100
/// has no callback for one, is kept to as much (#934).
pub(super) const MAX_STRING_SHAPE: usize = 64;

/// The callback set the primary parser is built with.
#[derive(Debug)]
pub(super) struct Unhandled {
    seen: Vec<Arc<str>>,
    /// The same shapes as one shared slice, rebuilt when a shape is added —
    /// at most 32 times in a terminal's life — so a snapshot pays one
    /// refcount rather than a copy.
    shared: Arc<[Arc<str>]>,
    overflow: u64,
    /// Hashes of the shapes [`overflow`](Self::overflow) has counted, at
    /// most [`MAX_OVERFLOW_TRACKED`] of them.
    overflow_seen: HashSet<u64>,
    /// How many sequences were put on record, listed already or not, and
    /// the entry of the newest: for a wait that ran out of time to name the
    /// one the output ends in — see [`reports`](Self::reports).
    reports: u64,
    newest: String,
    visual_bells: u64,
    /// Rows dropped off the front of the main screen's history since the
    /// emulator last took the count — see [`take_evicted`](Self::take_evicted).
    evicted: usize,
    /// The `OSC` vte dispatches next is an `OSC 1`, as the tracker read
    /// it — see [`expect_icon_name`](Self::expect_icon_name).
    icon_name: bool,
    /// What the tracker saw of the `OSC` vte dispatches next, when vte
    /// keeps only part of it — see [`CutOsc`].
    cut_osc: Option<CutOsc>,
    /// The sequence vt100 reports next is a query the responder answers or
    /// names — see [`expect_query`](Self::expect_query).
    query: bool,
    /// The intermediates and the final byte of the CSI vt100 reports next,
    /// which it reports without the intermediates, or with another final —
    /// see [`expect_misread`](Self::expect_misread).
    misread: Option<([u8; 2], u8)>,
    /// The parameters of the CSI vt100 reports next that the application
    /// wrote nothing in, as bits by position — see
    /// [`expect_omitted`](Self::expect_omitted).
    omitted: u32,
    /// The entry for the plain SGR vt100 reports next, as the application
    /// wrote it — see [`expect_written`](Self::expect_written).
    written: Option<String>,
    /// The content length of the last OSC recorded, before its entry was
    /// cut: how much of a body reached vt100, which the capture-bound
    /// tests read now that the entry no longer shows it (#694, #695).
    #[cfg(test)]
    pub(super) last_osc_len: usize,
}

impl Default for Unhandled {
    fn default() -> Self {
        Self {
            seen: Vec::new(),
            shared: Arc::from([] as [Arc<str>; 0]),
            overflow: 0,
            overflow_seen: HashSet::new(),
            reports: 0,
            newest: String::new(),
            visual_bells: 0,
            evicted: 0,
            icon_name: false,
            cut_osc: None,
            query: false,
            misread: None,
            omitted: 0,
            written: None,
            #[cfg(test)]
            last_osc_len: 0,
        }
    }
}

impl Unhandled {
    /// The distinct shapes, first seen first.
    pub(super) fn shapes(&self) -> Arc<[Arc<str>]> {
        Arc::clone(&self.shared)
    }

    /// Distinct shapes beyond [`MAX_UNSUPPORTED`], counted only: exact up
    /// to [`MAX_OVERFLOW_TRACKED`] of them.
    pub(super) fn overflow(&self) -> u64 {
        self.overflow
    }

    /// How many sequences were put on record, each time anew, where
    /// [`shapes`](Self::shapes) lists a shape once.
    pub(super) fn reports(&self) -> u64 {
        self.reports
    }

    /// The entry of the newest of them.
    pub(super) fn newest(&self) -> &str {
        &self.newest
    }

    /// `ESC g` seen.
    pub(super) fn visual_bells(&self) -> u64 {
        self.visual_bells
    }

    /// How many rows vt100 has dropped off the front of the main screen's
    /// history since the last call, and the count started over.
    ///
    /// vt100 drops one for every row a full history takes at the back, one
    /// for every row a single scroll moves past the history's whole length
    /// without keeping it, and every row ED 3 erases — each through
    /// `on_scroll`, which is what counts them here. The emulator needs the
    /// number because at the retention bound the history's length no
    /// longer moves when rows scroll in (#671).
    pub(super) fn take_evicted(&mut self) -> usize {
        std::mem::take(&mut self.evicted)
    }

    /// What the emulator does after every feed: what it said of a CSI that
    /// no callback took is forgotten, as when vte ignores the sequence.
    ///
    /// What it said of an `OSC` stays: an `OSC` ended by an ESC reaches vte
    /// only when the rewriters let that ESC go, with the byte after it,
    /// maybe a read later.
    pub(super) fn settle(&mut self) {
        self.query = false;
        self.misread = None;
        self.omitted = 0;
        self.written = None;
    }

    /// Tell the record that the sequence vt100 reports next is a query the
    /// responder answers or names, which is never unsupported. The emulator
    /// says so just before it feeds the query's final byte, alone, which
    /// is where vt100 dispatches it.
    ///
    /// The arms of `unhandled_csi` know the same queries by their shape,
    /// and vte's shape can differ from the tracker's: a trailing `;` is a
    /// parameter to vte, which hands it on as 0, and none to the tracker.
    /// So `CSI 18 ; t` was answered and listed as `^[[18;0t`, with a 0 the
    /// application never wrote, and `CSI > ; q` named and listed (#763).
    pub(super) fn expect_query(&mut self) {
        self.query = true;
    }

    /// Tell the record the intermediates vte collected for the CSI vt100
    /// reports next, the second 0 for none, which vt100 drops: it hands a
    /// CSI whose first intermediate is `SP` to `unhandled_csi` as if it had
    /// none, all but DECSCUSR, which it carries out. SL (`CSI 2 SP @`) was
    /// listed as `^[[2@`, ICH, which the grid does have, and `CSI 1 SP c`
    /// not at all, taken for DA1 (#764). The emulator says so just before
    /// it feeds the final byte, alone, and passes the one the application
    /// wrote: what vt100 would carry out with no callback, and xterm does
    /// not, reaches vt100 with a final it reports instead. That is DECSCUSR
    /// with a sub-parameter (#804), and a private mode or erase with an
    /// intermediate, whose first is the `?` (#958).
    pub(super) fn expect_misread(&mut self, intermediates: [u8; 2], fin: u8) {
        self.misread = Some((intermediates, fin));
    }

    /// Tell the record which parameters of the CSI vt100 reports next the
    /// application wrote nothing in, as bits by position. vte hands each
    /// on as 0, and the entry listed `CSI 9 ; t` as `^[[9;0t`, with a 0
    /// nobody wrote (#827). The emulator says so just before it feeds the
    /// final byte, alone, as for [`expect_misread`](Self::expect_misread).
    pub(super) fn expect_omitted(&mut self, omitted: u32) {
        self.omitted = omitted;
    }

    /// Tell the record the entry for the plain SGR vt100 reports next, as
    /// the application wrote it. vt100 reads the SGR the emulator's colour
    /// normalizer hands it, which is rewritten when vt100 would misread the
    /// application's, and vte hands an empty sub-parameter on as 0: so
    /// `58;5;3` was listed as `^[[58:5:3m`, the same entry as `58:5:3`, and
    /// `58:2::1:2:3` as `^[[58:2:0:1:2:3m`. The emulator says so just
    /// before it hands vt100 the SGR's final byte, and forgets it after;
    /// vt100 may report the SGR more than once from that one byte.
    pub(super) fn expect_written(&mut self, shape: String) {
        self.written = Some(shape);
    }

    /// Forget what [`expect_written`](Self::expect_written) said, once
    /// vt100 has read the SGR's final byte.
    pub(super) fn forget_written(&mut self) {
        self.written = None;
    }

    /// Tell the record what the tracker saw of the next `OSC` vte
    /// dispatches, which vte keeps only part of. The emulator says so just
    /// before it feeds the byte that ends the string. vte dispatches it at
    /// that byte, or for an ESC once the rewriters let the ESC go, with the
    /// byte after it, maybe a read later; nothing else is dispatched first
    /// either way. With more parameters than vt100's own forms take, it
    /// always reaches `unhandled_osc`, which takes this.
    pub(super) fn expect_cut_osc(&mut self, cut: CutOsc) {
        self.cut_osc = Some(cut);
    }

    /// Tell the record that the `OSC` vte dispatches next is an `OSC 1`,
    /// which sets the icon name, modelled nowhere. vt100 hands its name to
    /// `set_window_icon_name`, the callback it also hands the icon half of
    /// every `OSC 0`, whose title is the tracker's, and the two calls carry
    /// the same bytes. Only the tracker sees which number the string began
    /// with, so the emulator says so just before it feeds the byte that
    /// ends the string, as for [`expect_cut_osc`](Self::expect_cut_osc).
    ///
    /// The record used to hold the name back and drop it when a title with
    /// the same bytes came next, so whether an `OSC 1` followed by an
    /// `OSC 2` naming the same thing was listed depended on where the read
    /// split (#760).
    pub(super) fn expect_icon_name(&mut self) {
        self.icon_name = true;
    }

    /// List a DCS, APC, PM or SOS string that nothing carried out: its
    /// introducer, the opening bytes of its content as the tracker kept
    /// them, and the length of the whole content. vt100 has no callback for
    /// one, so none was ever listed (#934).
    pub(super) fn record_string(&mut self, introducer: u8, head: &[u8], len: u64) {
        self.record(string_shape(introducer, head, len));
    }

    fn record(&mut self, shape: String) {
        self.reports += 1;
        self.newest.clone_from(&shape);
        if self.seen.iter().any(|s| **s == *shape) {
            return;
        }
        if self.seen.len() >= MAX_UNSUPPORTED {
            // vt100 reports an SGR or a DEC mode list once for each
            // parameter it declines, and a program may send one shape every
            // frame: count a shape once, as the retained ones are listed
            // once.
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            shape.hash(&mut hasher);
            let hash = hasher.finish();
            if self.overflow_seen.contains(&hash) {
                return;
            }
            if self.overflow_seen.len() < MAX_OVERFLOW_TRACKED {
                self.overflow_seen.insert(hash);
            }
            self.overflow = self.overflow.saturating_add(1);
            return;
        }
        self.seen.push(Arc::from(shape));
        self.shared = self.seen.iter().cloned().collect();
    }
}

/// A CSI's entry in the order it is written: a private marker (`<`, `=`,
/// `>`, `?`), which vte hands over with the intermediates, then `params`,
/// the intermediates and the final byte.
fn csi_shape(collected: [Option<u8>; 2], params: &str, fin: char) -> String {
    let private = |b: &u8| (b'<'..=b'?').contains(b);
    let collected = || collected.into_iter().flatten();
    let mut shape = String::from("^[[");
    shape.extend(collected().filter(private).map(char::from));
    shape.push_str(params);
    shape.extend(collected().filter(|b| !private(b)).map(char::from));
    shape.push(fin);
    shape
}

/// `params` as they were written: `;` between parameters, `:` between the
/// sub-parameters of one, and nothing for a parameter in `omitted` (bits
/// by position), which the application left empty and vte reads as 0.
fn params_text(params: &[&[u16]], omitted: u32) -> String {
    // vte exposes an omitted parameter as one zeroed accumulator. Omitted
    // and explicit zero have the same default meaning, so keep the recorded
    // shape parameterless instead of inventing a `0` the application did
    // not write.
    if params.len() == 1 && params[0].len() == 1 && params[0][0] == 0 {
        return String::new();
    }

    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let empty = u32::try_from(i)
                .ok()
                .and_then(|i| omitted.checked_shr(i))
                .is_some_and(|bits| bits & 1 == 1);
            if empty && **p == [0] {
                String::new()
            } else {
                p.iter().map(u16::to_string).collect::<Vec<_>>().join(":")
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// The parameters of an `OSC` vte keeps: it stores sixteen and drops the
/// rest of the string.
const VTE_OSC_PARAMS: usize = 16;

/// What the tracker saw of an `OSC` that vte keeps only part of, which the
/// record is told before vte dispatches it (#762). The entry is then cut
/// where vte stopped, and says so with `…`; it ended there with nothing
/// to say so, and two strings that differ only past it were one entry.
/// And a palette query is told by the whole string, as the tracker tells
/// it: one for eight colours or more was named in a timeout and listed as
/// well, since the record took vte's sixteenth parameter for the last.
#[derive(Debug, Clone, Copy)]
pub(super) struct CutOsc {
    palette_query: bool,
}

impl CutOsc {
    /// The `OSC` whose content is `content`, as the tracker captured it,
    /// when vte keeps only part of it.
    pub(super) fn of(content: &[u8]) -> Option<Self> {
        let separators = content.iter().filter(|&&b| b == b';').count();
        (separators >= VTE_OSC_PARAMS).then(|| Self {
            palette_query: content.starts_with(b"4;") && content.ends_with(b"?"),
        })
    }
}

/// An OSC's entry: `^[]` and the parameters as written, `;` between them,
/// kept to [`MAX_STRING_SHAPE`] bytes of content and ending in `…` when
/// cut — here, or by vte (`dropped`). A cut falls on a character boundary
/// of the rendering, so it never leaves half a character.
fn osc_shape(params: &[&[u8]], dropped: bool) -> String {
    // Join no more than the bound and a character's worth past it: a
    // byte the rendering cannot decode only grows (to U+FFFD), so the
    // first `MAX_STRING_SHAPE` bytes of the rendering come from at most
    // that many bytes of the content.
    let take = MAX_STRING_SHAPE + 4;
    let mut content = Vec::with_capacity(take);
    let mut total = 0;
    for (i, p) in params.iter().enumerate() {
        let sep: &[u8] = if i > 0 { b";" } else { b"" };
        for part in [sep, p] {
            total += part.len();
            let room = take.saturating_sub(content.len());
            content.extend_from_slice(&part[..part.len().min(room)]);
        }
    }
    // The parsers are fed a stand-in for U+FFFD, which vt100 would drop
    // from the grid, and an entry shows what the application wrote, as the
    // title and the grid do (#761). The two are the same length, so the
    // cut below falls where it would have.
    let lossy = String::from_utf8_lossy(&content);
    let restored = super::vt100::restore_replacement(&lossy);
    let text = escape_controls(&restored);
    format!("^[]{}", clipped(&text, !dropped && total == content.len()))
}

/// The entry of a DCS, APC, PM or SOS string: `^[`, its introducer and its
/// content, clipped as an OSC's is. `head` is the start of a content of
/// `len` bytes, longer than an entry keeps where it is not the whole.
fn string_shape(introducer: u8, head: &[u8], len: u64) -> String {
    let text = escape_controls(&String::from_utf8_lossy(head));
    let whole = u64::try_from(head.len()).is_ok_and(|kept| kept == len);
    format!("^[{}{}", char::from(introducer), clipped(&text, whole))
}

/// Write control characters out so an entry never prints raw controls to
/// a terminal: C0 and DEL in caret form and C1 by number, as
/// [`unhandled_control`](Callbacks::unhandled_control) lists them (#1012).
fn escape_controls(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\0'..='\x1f' | '\x7f' => {
                text.push('^');
                text.push(char::from(c as u8 ^ 0x40));
            }
            '\u{80}'..='\u{9f}' => text.push_str(&format!("\\x{:02x}", u32::from(c))),
            _ => text.push(c),
        }
    }
    text
}

/// The first [`MAX_STRING_SHAPE`] bytes of a string's content as an entry
/// writes it, ending in `…` where that is not all of it: `text` is longer,
/// or is itself not the whole content. The cut falls between two characters.
fn clipped(text: &str, whole: bool) -> String {
    if whole && text.len() <= MAX_STRING_SHAPE {
        return text.to_owned();
    }
    let mut end = MAX_STRING_SHAPE.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// DEC private modes the sequence tracker keeps itself, so a set or reset
/// of one is termlens's business even though vt100 declines it — plus 9001,
/// win32-input-mode, which is not the application's at all: on Windows the
/// console asks its host for it in the preamble every child gets, and
/// termlens's answer is to keep sending VT. Recording it would put the
/// console's handshake in every Windows snapshot's list (#149).
const TRACKED_PRIVATE_MODES: &[u16] =
    &[9, 12, 1000, 1002, 1003, 1005, 1006, 1015, 1004, 2026, 9001];

/// DEC private modes vt100's own `decset` and `decrst` carry out. vt100
/// hands the whole list to `unhandled_csi` for each mode in it that it
/// declines, so a list that pairs one of these with a tracked mode reaches
/// the record though every mode in it took effect (#829).
const VT100_PRIVATE_MODES: &[u16] = &[1, 6, 7, 9, 25, 47, 1000, 1002, 1003, 1005, 1006, 1049, 2004];

/// Highlight tracking, a mouse mode termlens does not implement: setting it
/// stays on record. Resetting it is carried out, since that ends mouse
/// reporting whichever tracking mode is in force, as in xterm (#962).
const HIGHLIGHT_TRACKING: u16 = 1001;

/// DEC private modes that are off in termlens whatever a program sends, so
/// the reset of one asks for what there is anyway. The names are those of
/// xterm's `ctlseqs`; 2027, 2031 and 2048 are of other terminals.
///
/// Not here are the modes whose reset asks for something else than what
/// there is: 2 is the VT52 mode, with 1036 or 1039 off Alt sends no ESC, with
/// 1046 off there is no alternate screen, and with 1070 off a sixel picture
/// starts with the colours that an earlier one has set.
const OFF_ANYWAY: &[u16] = &[
    // The window: 132 columns, smooth scrolling, swapped colours, a toolbar,
    // a cursor that blinks by the menu, a scroll bar, keys that change the
    // font, the Tektronix window.
    3, 4, 5, 10, 13, 14, 30, 35, 38, 40, 95,
    // Text: a repair for `more`, national character sets, a bell at the
    // margin, a Backspace that goes back over a wrap, left and right margins.
    41, 42, 44, 45, 69, 1045,
    // On paper: a form feed behind a page, all of the screen or a part, and in
    // which form. A log of the output. Where a picture goes, and the cursor
    // after it.
    18, 19, 43, 46, 80, 8452,
    // Keys: a held key that repeats, the keypad's own codes, Backspace as
    // BS, an eighth bit for Alt, NumLock, Delete as DEL, other keyboards.
    8, 66, 67, 1034, 1035, 1037, 1050, 1051, 1052, 1053, 1060, 1061,
    // The mouse: arrow keys for the wheel, places in pixels, and what it
    // does in a line that readline edits.
    1007, 1016, 2001, 2002, 2003, 2005, 2006,
    // A view that scrolls, a selection, a window that a bell brings up.
    1010, 1011, 1014, 1040, 1041, 1042, 1043, 1044,
    // Widths by grapheme, and word of another theme or size.
    2027, 2031, 2048,
];

/// DEC private modes that are on in termlens whatever a program sends, so
/// the set of one asks for what there is anyway: Alt sends an ESC and the
/// key, the alternate screen can be used, and each sixel picture has colours
/// of its own, as in xterm (charproc.c 757). 8 is here and above, since no key
/// is held down in a test.
const ON_ANYWAY: &[u16] = &[8, 1036, 1039, 1046, 1070];

/// Whether a CSI other than a mode asks for what there is anyway, as
/// [`OFF_ANYWAY`] has it for the modes: `marks` are its private marker and
/// its intermediate, and `omitted` the parameters nobody wrote, as bits by
/// position. The attributes of text have their own place, `sgr` of the grid.
///
/// Most programs that try a new way to write keys send these at their end,
/// whether the terminal has taken it or not: vim `CSI > 4 ; m`, Neovim
/// `CSI > 4 ; 0 m`, and one written with crossterm `CSI < 1 u`.
fn asks_for_what_is_there(
    marks: (Option<u8>, Option<u8>),
    params: &[&[u16]],
    omitted: u32,
    fin: char,
) -> bool {
    let value = |at: usize| params.get(at).and_then(|p| p.first()).copied().unwrap_or(0);
    match (marks.0, marks.1, fin) {
        // XTMODKEYS, which keys are written with their modifiers. An option
        // without a value goes back to its first one: 2 for the arrows and
        // the function keys (`CSI 1 ; 5 A`), and 0 for all others.
        (Some(b'>'), None, 'm') => {
            let first = params.len() < 2 || omitted & 0b10 != 0;
            match value(0) {
                1 | 2 => first || value(1) == 2,
                0 | 3..=7 => first || value(1) == 0,
                _ => false,
            }
        }
        // XTFMTKEYS, in which form. All begin with 0.
        (Some(b'>'), None, 'f') => value(0) <= 7 && value(1) == 0,
        // And off: that is how the other keys are. The arrows and the
        // function keys would change.
        (Some(b'>'), None, 'n') => value(0) == 4,
        // kitty's flags for the keyboard. None is ever set, so there is
        // nothing to take back, and 3 takes flags away.
        (Some(b'<'), None, 'u') => true,
        (Some(b'>'), None, 'u') => value(0) == 0,
        (Some(b'='), None, 'u') => value(0) == 0 || value(1) == 3,
        // Cells that an erase spares (DECSCA), a status line (DECSASD and
        // DECSSDT), the lights of the keyboard (DECLL), a printer that gets
        // the output (MC), and the cursor of the Linux console.
        (None, Some(b'"'), 'q') => matches!(value(0), 0 | 2),
        (None, Some(b'$'), '}' | '~') => value(0) == 0,
        (None, None, 'q') => params.iter().all(|p| **p == [0]),
        (None | Some(b'?'), None, 'i') => value(0) == 4,
        (Some(b'?'), None, 'c') => value(0) == 0,
        _ => false,
    }
}

impl Callbacks for Unhandled {
    fn visual_bell(&mut self, _: &mut crate::vt::Screen) {
        self.visual_bells = self.visual_bells.saturating_add(1);
    }

    fn on_scroll(&mut self, alternate_screen: bool) {
        // The alternate screen keeps no history: every row it scrolls off
        // arrives here, and none of them is the main screen's.
        if !alternate_screen {
            self.evicted = self.evicted.saturating_add(1);
        }
    }

    fn set_window_icon_name(&mut self, _: &mut crate::vt::Screen, name: &[u8]) {
        // `OSC 1 ; name` sets the icon name, which nothing models, and
        // vt100 hands its two-operand form here rather than to
        // `unhandled_osc`, so it was listed nowhere (#760). The icon half
        // of an `OSC 0` comes here too, and that sequence is no gap, since
        // its title is the tracker's: only the tracker's word tells the
        // two apart.
        if std::mem::take(&mut self.icon_name) {
            self.record(osc_shape(&[b"1", name], false));
        }
    }

    fn resize(&mut self, _: &mut crate::vt::Screen, (rows, cols): (u16, u16)) {
        // The grid's size is the test's to set, so the request is not
        // honoured — and that is exactly what makes it worth recording.
        self.record(format!("^[[8;{rows};{cols}t"));
    }

    fn unhandled_control(&mut self, _: &mut crate::vt::Screen, b: u8) {
        // SO and SI are the locking shifts the tracker handles.
        if matches!(b, 0x0e | 0x0f) {
            return;
        }
        self.record(match b {
            0x7f => "^?".to_owned(),
            0..=0x1f => format!("^{}", (b + 0x40) as char),
            other => format!("\\x{other:02x}"),
        });
    }

    fn unhandled_escape(
        &mut self,
        _: &mut crate::vt::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        b: u8,
    ) {
        // Designations (`ESC ( 0` …), HTS, SS2/SS3: the tracker's. And ST
        // (`ESC \`), which is not a sequence of its own but the terminator
        // of the OSC, DCS or APC string that came before it — the string
        // parser hands the ESC back and the backslash arrives here.
        // DECID (`ESC Z`) is a query the responder answers (#833). The
        // 96-character and `%` designations the tracker takes are the
        // tracker's too, in the shapes it takes them in (#824).
        let designation = match (i1, i2) {
            (Some(b'(' | b')' | b'*' | b'+'), None) => true,
            (Some(b'(' | b')' | b'*' | b'+'), Some(b'%')) => {
                matches!(b, b'0' | b'2' | b'3' | b'5' | b'6' | b'=')
            }
            (Some(b'-' | b'.' | b'/'), None) => b == b'A',
            _ => false,
        };
        // What asks for what there is anyway: text in UTF-8 (`ESC % G`),
        // answers without C1 controls (`ESC SP F`), a row of single width
        // (`ESC # 5`), cells that an erase does not spare (`ESC W`), and no
        // VT52 mode (`ESC <`).
        let anyway = matches!(
            (i1, i2, b),
            (Some(b'%'), None, b'G')
                | (Some(b' '), None, b'F')
                | (Some(b'#'), None, b'5')
                | (None, None, b'W' | b'<')
        );
        if designation || anyway || (i1.is_none() && matches!(b, b'H' | b'N' | b'O' | b'Z' | b'\\'))
        {
            return;
        }
        let mut shape = String::from("^[");
        shape.extend(i1.map(char::from));
        shape.extend(i2.map(char::from));
        shape.push(char::from(b));
        self.record(shape);
    }

    fn unhandled_csi(
        &mut self,
        _: &mut crate::vt::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let misread = self.misread.take();
        // Read, not taken: vt100 reports a mode list once for each mode
        // it declines, all from one dispatch, and `settle` ends it.
        let omitted = self.omitted;
        if std::mem::take(&mut self.query) {
            return;
        }
        // None of these is the tracker's, which reads `SP` only for
        // DECSCUSR and not with a sub-parameter, and `?` with an
        // intermediate only for DECRQM, so each is on record, as vte
        // collected it and with the final the application wrote.
        if let Some((intermediates, fin)) = misread {
            let collected = intermediates.map(|b| (b != 0).then_some(b));
            self.record(csi_shape(
                collected,
                &params_text(params, omitted),
                char::from(fin),
            ));
            return;
        }
        // vte hands the private marker (`<`, `=`, `>`, `?`) over as the
        // first intermediate; a real intermediate (`$`, `!`, `SP`) follows
        // it or stands alone.
        let (prefix, intermediate) = match (i1, i2) {
            (Some(p @ (b'<' | b'=' | b'>' | b'?')), other) => (Some(p), other),
            (other, None) => (None, other),
            (a, b) => (a, b),
        };
        let first = params.first().and_then(|p| p.first()).copied();
        let handled = match (prefix, intermediate, c) {
            // The emulator carries out every SGR parameter it knows and
            // hands the sequence over for the others, so one that comes here
            // holds a parameter that took no effect.
            (None, None, 'm') => false,
            // Nothing below is the tracker's with a sub-parameter: it reads
            // one only for ED, DECSTBM, IL and DL, which vt100 carries out,
            // and xterm ignores these forms. Read by their values alone,
            // `CSI 6:1 n` and `CSI 4:4 h` were answered by nobody and named
            // nowhere (#757).
            _ if params.iter().any(|p| p.len() > 1) => false,
            // Tab motions, by their first parameter (#802), and the DSR
            // queries the responder answers or names.
            (None, None, 'I' | 'Z' | 'n') => true,
            // DA1 and DA2 as the responder answers them, by a first
            // parameter of 0 or none, whatever follows it (#807); and TBC
            // for the stop at the cursor or all of them. xterm does nothing
            // for any other first parameter (charproc.c 4098, 4224 and
            // 4301), and neither does termlens: these arms took every
            // parameter for the tracker's, and `CSI 1 c` and `CSI 1 g` were
            // reported nowhere (#804).
            (None | Some(b'>'), None, 'c') => matches!(first, None | Some(0)),
            (None, None, 'g') => matches!(first, Some(0 | 3)),
            // The window reports the responder answers (14, 16, 18) and the
            // ones it names in a timeout, and a title put aside or brought
            // back — `seq.rs`'s own predicates. Everything else in the
            // family nobody honoured.
            (None, None, 't') => {
                let second = params.get(1).and_then(|p| p.first());
                let [first, second] = [first.as_ref(), second].map(|p| p.map_or(0, |&p| p.into()));
                super::seq::is_window_report(first) || super::seq::is_title_stack(first, second)
            }
            // DECSTR, DECSCUSR, DECRQM and the mode reports.
            (None, Some(b'!'), 'p') | (None, Some(b' '), 'q') => true,
            (_, Some(b'$'), 'p' | 'y') => true,
            // The kitty keyboard probe and XTSMGRAPHICS, which the
            // responder names in a timeout (#641).
            (Some(b'?'), None, 'u' | 'S') => true,
            // The prefixed queries `seq.rs` answers or names, in the shapes
            // it claims them in: DECXCPR (`CSI ? 6 n`, answered) and every
            // other `CSI ? Ps n` or `CSI = Ps n`, DA3 (`CSI = c`) and
            // XTVERSION (`CSI > q`), both by a first parameter of 0 as DA1
            // (#807, #957). These were listed here while the responder
            // handled them (#691).
            (Some(b'?' | b'='), None, 'n') => true,
            (Some(b'='), None, 'c') | (Some(b'>'), None, 'q') => {
                matches!(first, None | Some(0))
            }
            // The private modes the tracker keeps, beside the ones vt100
            // carries out itself, and those asked to be as they are; any
            // other private mode vt100 declined is one nobody honoured.
            (Some(b'?'), None, 'h' | 'l') => params.iter().flat_map(|p| p.iter()).all(|m| {
                let anyway = if c == 'l' { OFF_ANYWAY } else { ON_ANYWAY };
                TRACKED_PRIVATE_MODES.contains(m)
                    || VT100_PRIVATE_MODES.contains(m)
                    || (c == 'l' && *m == HIGHLIGHT_TRACKING)
                    || anyway.contains(m)
            }),
            // The ANSI modes: insert and new line mode, which the grid
            // carries out, and those asked to be as they are. Of ECMA-48's
            // others only SRM (12) is on, xterm's default: what is sent is
            // not echoed. `CSI 34 h` is tmux's and screen's for a cursor as
            // usual.
            (None, None, 'h') => params.iter().all(|p| matches!(p, [4 | 12 | 20 | 34])),
            (None, None, 'l') => params.iter().all(|p| matches!(p, [1..=11 | 13..=20])),
            marks => asks_for_what_is_there((marks.0, marks.1), params, omitted, c),
        };
        if handled {
            return;
        }
        if let Some(written) = self
            .written
            .as_ref()
            .filter(|_| (prefix, intermediate, c) == (None, None, 'm'))
        {
            self.record(written.clone());
            return;
        }
        self.record(csi_shape([i1, i2], &params_text(params, omitted), c));
    }

    fn unhandled_osc(&mut self, _: &mut crate::vt::Screen, params: &[&[u8]]) {
        // Links and the clipboard are the tracker's in every form. The
        // colour and palette codes are the tracker's only as questions —
        // the responder answers `10;?` and `11;?` and names `4;n;?` in a
        // timeout — because the same codes also *set* (`10;#ff0000`,
        // `4;1;rgb:…`), and a set is not a question: exempting the bare
        // number dropped the set from this record too, so an application
        // repainting its palette got the wrong colours with nothing saying
        // why (#392).
        // Exempt exactly what `seq.rs` claims, and in the same shapes it
        // claims them in. A dynamic-colour string is the responder's only
        // when it asks and sets nothing: xterm reads `10;#ff0000;?` as a
        // set of 10 and a question about 11, and the set belongs here. A
        // palette query is any `4;…?`, which is the rule `seq.rs` applies
        // to it.
        let cut = self.cut_osc.take();
        // An `OSC 1` with other than one operand comes here, not to
        // `set_window_icon_name`, and the tracker's word for it ends with
        // it: left over, it would list the icon half of the next `OSC 0`.
        self.icon_name = false;
        let colour_query = match params.first() {
            // The dynamic colours, 10 to 19, when every parameter after the
            // code asks for one or is empty: the responder answers 10 and 11
            // and names the rest, as `seq.rs` reads the list (#691, #833),
            // and an empty one sets nothing, in xterm's
            // `ChangeColorsRequest` (misc.c 3685-3694) as here, but moves
            // the next to the colour after: `10;;?` asks for 11. Only `?`
            // counted, so `10;?;` and `10;;?` were answered and listed. A
            // parameter that sets a colour is honoured by nobody, and keeps
            // the string here.
            Some(&[b'1', b'0'..=b'9']) => {
                params.len() >= 2 && params[1..].iter().all(|p| *p == b"?" || p.is_empty())
            }
            Some(&b"4") => cut.map_or_else(
                || matches!(params.last(), Some(&b"?")),
                |cut| cut.palette_query,
            ),
            _ => false,
        };
        // The colours back to the terminal's own, which nothing here has
        // changed: those of the palette (104), the special ones (105), and
        // each of 10 to 19 (110 to 119). And a string with nothing in it:
        // kitty's reset begins with one, to end a string that is still open.
        let colour_reset = matches!(
            params.first(),
            Some(&b"104" | &b"105" | &[b'1', b'1', b'0'..=b'9'])
        );
        let empty = params.iter().all(|p| p.is_empty());
        // The title is the tracker's too, in every form that names one:
        // vt100 takes only the exact two-operand `0;title` and `2;title`,
        // so a title with a `;` in it — a shell's `make; test` — reached
        // here while `title()` reported it whole (#625).
        let title = matches!(params.first(), Some(&b"0" | &b"2")) && params.len() > 1;
        if matches!(params.first(), Some(&b"8" | &b"52"))
            || colour_query
            || colour_reset
            || empty
            || title
        {
            return;
        }
        #[cfg(test)]
        {
            self.last_osc_len =
                params.iter().map(|p| p.len()).sum::<usize>() + params.len().saturating_sub(1);
        }
        self.record(osc_shape(params, cut.is_some()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed(bytes: &[u8]) -> crate::vt::Parser<Unhandled> {
        let mut parser = crate::vt::Parser::new_with_callbacks(
            super::super::vt100::nz(4),
            super::super::vt100::nz(20),
            0,
            Unhandled::default(),
        );
        parser.process(bytes);
        // What the emulator does after every feed.
        parser.callbacks_mut().settle();
        parser
    }

    fn shapes(bytes: &[u8]) -> Vec<String> {
        fed(bytes)
            .callbacks()
            .shapes()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// The rows vt100 drops off the front of the main screen's history are
    /// counted, and taking the count starts it over (#671). The alternate
    /// screen keeps no history, and its rows are none of the main one's.
    #[test]
    fn the_rows_a_full_history_drops_are_counted_and_the_alternate_screens_are_not() {
        let mut parser = crate::vt::Parser::new_with_callbacks(
            super::super::vt100::nz(2),
            super::super::vt100::nz(10),
            2,
            Unhandled::default(),
        );
        // Three rows scroll off a two-row screen into a two-row history,
        // which keeps the last two of them.
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5");
        assert_eq!(parser.screen().scrollback_len(), 2);
        assert_eq!(parser.callbacks_mut().take_evicted(), 1);
        assert_eq!(parser.callbacks_mut().take_evicted(), 0);
        parser.process(b"\x1b[?1049ha\r\nb\r\nc\r\nd\x1b[?1049l");
        assert_eq!(parser.callbacks_mut().take_evicted(), 0);
        // A shorter screen pushes a row and drops one, through the parser's
        // own resize; ED 3 erases the two left.
        parser.set_size(super::super::vt100::nz(1), super::super::vt100::nz(10));
        assert_eq!(parser.callbacks_mut().take_evicted(), 1);
        parser.process(b"\x1b[3J");
        assert_eq!(parser.callbacks_mut().take_evicted(), 2);
    }

    #[test]
    fn line_wrap_is_honoured_on_and_off() {
        // Every ncurses program sends `CSI ? 7 h` at startup (`smam`), and
        // naming it made an empty `unsupported()` impossible for any of them
        // (#581). Off was named until the grid could do without the wrap.
        for both in ["?7", "?7;1000", "?1004;7;25"] {
            let bytes = format!("\x1b[{both}h\x1b[{both}l");
            assert_eq!(shapes(bytes.as_bytes()), [] as [String; 0], "{both}");
        }
        assert_eq!(
            shapes(b"\x1b[?7;69h\x1b[?1046;7l"),
            ["^[[?7;69h", "^[[?1046;7l"]
        );
    }

    /// vt100 hands the whole list on for each mode it declines, so a list
    /// that pairs one of its own modes with a tracked one was listed,
    /// though every mode in it took effect (#829).
    #[test]
    fn a_mode_list_of_vt100_and_tracked_modes_is_not_listed() {
        for list in [
            &b"\x1b[?2004;1004h"[..],
            b"\x1b[?25;2026h\x1b[?2026l",
            b"\x1b[?7;25h\x1b[?7;25l",
            b"\x1b[?1;1015h",
            b"\x1b[?1049;1004h",
            b"\x1b[?6;9;47;1004l",
        ] {
            assert_eq!(
                shapes(list),
                [] as [String; 0],
                "{}",
                String::from_utf8_lossy(list)
            );
        }
        // A mode nobody honours still puts its list on record.
        assert_eq!(shapes(b"\x1b[?25;69h"), ["^[[?25;69h"]);
        assert_eq!(shapes(b"\x1b[?1046;7l"), ["^[[?1046;7l"]);
    }

    #[test]
    fn a_sequence_nobody_honours_is_recorded_once_in_its_written_form() {
        assert_eq!(
            shapes(b"\x1b[2h\x1b[2h\x1b6\x1b]9;hi\x07\x05\x1b[?69h"),
            ["^[[2h", "^[6", "^[]9;hi", "^E", "^[[?69h"]
        );
    }

    /// DECID (`ESC Z`) is a query the responder answers as DA1 (#833).
    #[test]
    fn decid_is_not_recorded() {
        assert_eq!(shapes(b"\x1bZ\x1b#Z"), ["^[#Z"]);
    }

    /// The `CSI … t` family splits four ways, and only one of them belongs
    /// in this record: the reports the responder answers and the ones it
    /// names in a timeout are already accounted for elsewhere, so listing
    /// them here would report the same sequence twice, and the tracker puts
    /// titles aside and brings them back. Moving the window, say, is
    /// honoured by nobody, which is what `Screen::unsupported()` is for.
    #[test]
    fn a_window_operation_is_reported_but_the_reports_and_the_titles_are_not() {
        assert_eq!(shapes(b"\x1b[3;0;0t\x1b[9;1t"), ["^[[3;0;0t", "^[[9;1t"]);
        for titles in [
            "\x1b[22t\x1b[23t",
            "\x1b[22;t\x1b[23;t",
            "\x1b[22;0;0t\x1b[23;0;0t",
            "\x1b[22;1t\x1b[23;1t",
            "\x1b[22;2;3t\x1b[23;2;3t",
        ] {
            assert!(shapes(titles.as_bytes()).is_empty(), "{titles:?}");
        }
        // A name that no terminal knows, and a form that is not the
        // tracker's.
        for other in ["22;3t", "23;3t", "22:0t", "22;0:1t", "?22;0t"] {
            let listed = shapes(format!("\x1b[{other}").as_bytes());
            assert_eq!(listed.len(), 1, "{other:?}: {listed:?}");
        }
        assert!(shapes(b"\x1b[14t\x1b[16t\x1b[18t").is_empty());
        // Named in the timeout note by `seq.rs`, so not unsupported here.
        assert!(shapes(b"\x1b[11t\x1b[13t\x1b[19t\x1b[20t\x1b[21t").is_empty());
        // By the first parameter, as the responder claims them (#957).
        assert!(shapes(b"\x1b[18;0t\x1b[11;1;2t").is_empty());
        assert_eq!(shapes(b"\x1b[1;18t"), ["^[[1;18t"]);
        // The screen's pixel size and the `; 2` reports, named since #692.
        assert!(shapes(b"\x1b[15t\x1b[14;2t\x1b[13;2t").is_empty());
    }

    /// A private marker is written before the parameters: kitty's push of
    /// keyboard flags is `CSI > flags u`. `<` was written behind them, as in
    /// `^[[1<u`, a sequence that does not exist (#759). A report of the mouse
    /// that a program prints begins with it.
    #[test]
    fn an_entry_has_its_private_marker_before_the_parameters() {
        assert_eq!(shapes(b"\x1b[>1u"), ["^[[>1u"]);
        assert_eq!(shapes(b"\x1b[=1u"), ["^[[=1u"]);
        assert_eq!(shapes(b"\x1b[<0;3;4M"), ["^[[<0;3;4M"]);
        // The query form is answered by the responder, so it stays out.
        assert!(shapes(b"\x1b[?u").is_empty());
    }

    /// XTMODKEYS's "disable" (`CSI > Ps n`) is a setting nobody honours,
    /// not a question, so it belongs here (#692), all but the one that is
    /// off anyway (4).
    #[test]
    fn xtmodkeys_disable_is_unsupported() {
        assert_eq!(shapes(b"\x1b[>1n\x1b[>4n\x1b[>n"), ["^[[>1n", "^[[>n"]);
    }

    /// The title is the tracker's in every form it reads one from, `;` in
    /// it or not; vt100 takes only the exact two-operand shape, and the rest
    /// reached this record while `title()` reported them whole (#625).
    #[test]
    fn a_title_is_never_unsupported_whatever_it_contains() {
        assert!(shapes(b"\x1b]2;make; test\x07ok").is_empty());
        assert!(shapes(b"\x1b]0;a;b;c\x1b\\ok").is_empty());
        // An OSC 0 or 2 with no title at all sets nothing, and says so.
        assert_eq!(shapes(b"\x1b]2\x07"), ["^[]2"]);
        // The icon name is not modelled, with or without a `;`.
        assert_eq!(shapes(b"\x1b]1;a;b\x07"), ["^[]1;a;b"]);
    }

    /// `OSC 1 ; name` sets the icon name, which nothing models, and vt100
    /// hands the two-operand form to a callback of its own, so it was
    /// listed nowhere (#760). That callback also gets the icon half of
    /// every `OSC 0`, whose title is the tracker's, with the same bytes, so
    /// an icon name is listed on the tracker's word, which the emulator
    /// gives just before the byte that ends the string, and only on it.
    #[test]
    fn an_icon_name_is_listed_on_the_trackers_word() {
        /// One `OSC` ended by BEL, the word given before the BEL when
        /// `icon`, then what the emulator does after a feed.
        fn osc(parser: &mut crate::vt::Parser<Unhandled>, body: &[u8], icon: bool) {
            parser.process(&[b"\x1b]", body].concat());
            if icon {
                parser.callbacks_mut().expect_icon_name();
            }
            parser.process(b"\x07");
            parser.callbacks_mut().settle();
        }
        let mut parser = fed(b"");
        osc(&mut parser, b"1;tab", true);
        // The same name as the title is still an icon name set.
        osc(&mut parser, b"2;tab", false);
        // An `OSC 0`'s icon half, with no word, is not listed.
        osc(&mut parser, b"0;both", false);
        parser.process(b"\x1b[2h");
        // An `OSC 1` with another operand is listed by `unhandled_osc`,
        // which takes the word: the `OSC 0` after it is not listed.
        osc(&mut parser, b"1;a;b", true);
        osc(&mut parser, b"0;next", false);
        osc(&mut parser, b"1;", true);
        let listed: Vec<String> = parser
            .callbacks()
            .shapes()
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(listed, ["^[]1;tab", "^[[2h", "^[]1;a;b", "^[]1;"]);
    }

    /// A mode list is handled only when every mode in it is: insert mode
    /// with a locked keyboard (KAM) is KAM dropped, in either order (#625).
    #[test]
    fn an_ansi_mode_list_is_handled_only_when_every_mode_is() {
        assert_eq!(shapes(b"x\x1b[4;2h"), ["^[[4;2h"]);
        assert_eq!(shapes(b"x\x1b[2;4h"), ["^[[2;4h"]);
        assert!(shapes(b"x\x1b[4;20h\x1b[20;12;4h").is_empty());
        assert_eq!(shapes(b"x\x1b[4;12l"), ["^[[4;12l"]);
        assert!(shapes(b"x\x1b[4h\x1b[4;4l").is_empty());
    }

    /// XTSMGRAPHICS is a question the responder names in a timeout, so it
    /// is accounted for there and not here (#641).
    #[test]
    fn xtsmgraphics_is_a_question_not_an_unsupported_sequence() {
        assert!(shapes(b"\x1b[?1;1;0S\x1b[?2;1;0S").is_empty());
    }

    /// An SGR parameter with a sub-parameter is read by nobody, but for a
    /// colour and the kinds of an underline. So the sequence is on record
    /// even when every value in it is one that the emulator carries out as a
    /// plain parameter (#688).
    #[test]
    fn an_sgr_sub_parameter_is_recorded_whatever_its_values() {
        assert_eq!(
            shapes(b"\x1b[5:6m\x1b[9:9:9m\x1b[5;8:8m\x1b[4:6m\x1b[4:3:1m"),
            ["^[[5:6m", "^[[9:9:9m", "^[[5;8:8m", "^[[4:6m", "^[[4:3:1m"]
        );
        // The plain forms are carried out (#320).
        assert!(shapes(b"\x1b[5m\x1b[5;6;8;9;25;28;29m").is_empty());
    }

    /// An SGR is honoured when each of its parameters is. ncurses's `sgr`
    /// for `xterm-256color` writes blinking text as `ESC[0;5m` and invisible
    /// text as `ESC[0;8m`, and both were listed beside a cell showing them
    /// (#754).
    #[test]
    fn an_sgr_is_recorded_only_for_a_parameter_nobody_honours() {
        let mut listed = Vec::new();
        for sgr in [
            &b"\x1b(B\x1b[0;5m"[..],
            b"\x1b[0;8m",
            b"\x1b[0;1;5m",
            b"\x1b[31;9m",
            b"\x1b[;5m",
            b"\x1b[38;5;196;5m",
            b"\x1b[38;2;1;2;255;8m",
            b"\x1b[38:5:196;6m",
            b"\x1b[48:2:1:2:3;29m",
            b"\x1b[5;2;22;3;23;4;24;7;27;39;49;90;97;100;107;37;40;47m",
        ] {
            listed.extend(shapes(sgr));
        }
        assert!(listed.is_empty(), "{listed:?}");
        // One parameter that nobody honours keeps the sequence on record:
        // another font, overline, and the extended colours vt100 cannot
        // read — no colour form, an index past 255, a missing argument, a
        // missing form.
        for sgr in [
            "5;11",
            "0;5;53",
            "38;3;5",
            "5;38;5;300",
            "5;38:5:300",
            "5;48:2:1:2:256",
            "5;38;2;1;2",
            "5;48",
        ] {
            assert_eq!(
                shapes(format!("\x1b[{sgr}m").as_bytes()),
                [format!("^[[{sgr}m")],
                "{sgr}"
            );
        }
    }

    #[test]
    fn parameterless_sequences_are_recorded_without_a_synthetic_zero() {
        // The `>`-prefixed shape is XTMODKEYS's for function keys without
        // modifiers (`CSI > n`): this used `CSI > q`, which is XTVERSION, a
        // question the responder names and so not unsupported (#691).
        assert_eq!(
            shapes(b"\x1b[s\x1b[>n\x1b[?h\x1b[2h\x1b[?69h\x1b[58;5;1m"),
            ["^[[s", "^[[>n", "^[[?h", "^[[2h", "^[[?69h", "^[[58;5;1m",]
        );
    }

    /// The colour and palette codes set as well as ask. The exemption is
    /// the responder's, not the number's: a set (`OSC 4;1;rgb:…`,
    /// `OSC 10;#ff0000`) is honoured by nobody and lands here, while the
    /// `?` forms stay out of the record — `10;?` and `11;?` are answered
    /// and `4;n;?` is named in a timeout — and a code nobody tracks at all
    /// still lands here as it always did (#392).
    #[test]
    fn a_colour_set_is_reported_but_its_query_is_not() {
        for (bytes, expected) in [
            (
                &b"\x1b]4;1;rgb:ff/00/00\x07"[..],
                vec!["^[]4;1;rgb:ff/00/00"],
            ),
            (&b"\x1b]10;#ff0000\x07"[..], vec!["^[]10;#ff0000"]),
            (&b"\x1b]11;#00ff00\x07"[..], vec!["^[]11;#00ff00"]),
            (&b"\x1b]10;?\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]11;?\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]4;1;?\x07"[..], Vec::<&str>::new()),
            // A palette query is any `4;…?`, which is what `seq.rs` names.
            (&b"\x1b]4;1;rgb:ff/00/00;2;?\x07"[..], Vec::<&str>::new()),
            // A list of dynamic-colour queries, from any of 10 to 19, is
            // the responder's, answered or named (#833).
            (&b"\x1b]10;?;?\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]17;?\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]13;?;?;?\x07"[..], Vec::<&str>::new()),
            // An empty parameter sets nothing, in xterm as here, and moves
            // the next to the colour after: `10;;?` asks for 11. These were
            // answered and listed.
            (&b"\x1b]10;?;\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]10;;?\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]10;;\x07"[..], Vec::<&str>::new()),
            (&b"\x1b]10;;#ff0000\x07"[..], vec!["^[]10;;#ff0000"]),
            // xterm reads these as a set and a query, one colour each. The
            // responder answers the query, and the set, honoured by
            // nobody, keeps the string in the record.
            (&b"\x1b]10;#ff0000;?\x07"[..], vec!["^[]10;#ff0000;?"]),
            (
                &b"\x1b]10;?;rgb:ff/00/00\x07"[..],
                vec!["^[]10;?;rgb:ff/00/00"],
            ),
            // A code past xterm's dynamic colours is no colour query.
            (&b"\x1b]20;?\x07"[..], vec!["^[]20;?"]),
            (&b"\x1b]777;x\x07"[..], vec!["^[]777;x"]),
        ] {
            assert_eq!(
                shapes(bytes),
                expected,
                "{}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    /// The prefixed queries the responder answers or names are accounted
    /// for there, like their unprefixed kin, and `OSC 12 ; ?` with the
    /// other colour queries. Each row here was listed (#691).
    #[test]
    fn the_prefixed_queries_the_responder_answers_or_names_are_not_reported() {
        let mut listed = Vec::new();
        for (label, bytes) in [
            ("DECXCPR, answered", &b"\x1b[?6n"[..]),
            ("XTVERSION, named", b"\x1b[>q"),
            ("XTVERSION with its 0, named", b"\x1b[>0q"),
            ("DA3, named", b"\x1b[=c"),
            ("a private DSR, named", b"\x1b[?996n"),
            ("another private DSR, named", b"\x1b[?5n"),
            ("the cursor colour query, named", b"\x1b]12;?\x07"),
        ] {
            listed.extend(shapes(bytes).into_iter().map(|shape| (label, shape)));
        }
        assert!(listed.is_empty(), "{listed:?}");
        // What the responder does not claim stays on record: XTVERSION
        // takes no parameter but 0, and `OSC 12` sets as well as asks.
        assert_eq!(shapes(b"\x1b[>1q"), ["^[[>1q"]);
        assert_eq!(shapes(b"\x1b]12;#ff0000\x07"), ["^[]12;#ff0000"]);
    }

    /// An unhandled OSC is kept to a prefix that names it, not whole: an
    /// iTerm2 inline image is an OSC, and its whole payload sat in the
    /// list, up to 32 of them (#695).
    #[test]
    fn a_long_osc_is_kept_to_a_prefix_that_names_it() {
        let head = "1337;File=name=aW1hZ2UucG5n;size=1048576;inline=1:";
        let mut image = format!("\x1b]{head}").into_bytes();
        image.resize(image.len() + (1 << 20), b'A');
        image.push(0x07);
        let kept = shapes(&image);
        let expected = format!("^[]{head}{}…", "A".repeat(MAX_STRING_SHAPE - head.len()));
        assert_eq!(
            kept.iter().map(String::len).collect::<Vec<_>>(),
            [expected.len()]
        );
        assert_eq!(kept, [expected]);
        // At the bound, nothing is cut and nothing is added.
        let whole = format!("777;{}", "b".repeat(MAX_STRING_SHAPE - 4));
        assert_eq!(
            shapes(format!("\x1b]{whole}\x07").as_bytes()),
            [format!("^[]{whole}")]
        );
        // One byte past it, the cut shows.
        let over = format!("{whole}b");
        assert_eq!(
            shapes(format!("\x1b]{over}\x07").as_bytes()),
            [format!("^[]{whole}…")]
        );
        // A cut never splits a character: `é` is two bytes, and the one
        // that would straddle the bound is left out whole.
        let wide = format!("1337;{}", "é".repeat(MAX_STRING_SHAPE));
        let kept = shapes(format!("\x1b]{wide}\x07").as_bytes());
        let prefix = format!("1337;{}", "é".repeat((MAX_STRING_SHAPE - 5) / 2));
        assert_eq!(prefix.len(), MAX_STRING_SHAPE - 1);
        assert_eq!(kept, [format!("^[]{prefix}…")]);
    }

    #[test]
    fn what_the_tracker_handles_is_not_reported() {
        let ours = b"\x1bH\x1b[3g\x1b[2I\x1b[1Z\x1b[4h\x1b[4l\x1b[6n\x1b[c\x1b[>c\x1b[18t\
                     \x1b(0\x1b)0\x1bN\x1bO\x1b[!p\x1b[2 q\x1b[?2026$p\x1b[?1004h\x1b[?2026h\
                     \x1b[?2026l\x1b[?1000h\x1b[?u\x1b]8;;http://x\x1b\\\x1b]52;c;aGk=\x07\
                     \x1b]11;?\x07\x0e\x0f";
        assert_eq!(shapes(ours), Vec::<String>::new());
    }

    /// What the tracker handles, it handles without a sub-parameter: it
    /// reads one only on ED, DECSTBM, IL and DL, and xterm ignores these
    /// forms as well, so none is answered, named or set. The arms above
    /// read the values alone and hid every one (#757); `CSI ? 996:1 n` was
    /// listed until #691 hid it.
    #[test]
    fn what_the_tracker_handles_with_a_sub_parameter_is_reported() {
        for shape in [
            "?996:1n",
            "6:1n",
            "4:4h",
            "?1000:1000h",
            "?7:1h",
            "0:1c",
            ">0:1c",
            "=0:1c",
            "?1:1S",
            "?1:1u",
            "3:1g",
            "2:1I",
            "1:1Z",
            "1:2!p",
            "7:1 q",
            "?2026:1$p",
            "18:1t",
        ] {
            assert_eq!(
                shapes(format!("\x1b[{shape}").as_bytes()),
                [format!("^[[{shape}")],
                "{shape}"
            );
        }
        // Written plain, each is the tracker's or the responder's, as before.
        assert!(shapes(b"\x1b[?996n\x1b[6n\x1b[4h\x1b[?1000h\x1b[?7h\x1b[c\x1b[3g").is_empty());
    }

    /// DA1 and DA2 are answered, and DA3 named, only for a first parameter
    /// of 0 or none, whatever follows it (#807), and TBC is carried out
    /// only for 0 and 3, by its first parameter (#802). xterm does nothing
    /// for any other first parameter (charproc.c 4098, 4224, 4281 and
    /// 4301), and neither does termlens, but the arms took every parameter
    /// for the tracker's (#804).
    #[test]
    fn da_and_tbc_with_a_parameter_nobody_takes_are_reported() {
        for shape in [
            "1c", "1;0c", ">1c", ">2;0c", "=1c", "=1;0c", "1g", "2g", "4g",
        ] {
            assert_eq!(
                shapes(format!("\x1b[{shape}").as_bytes()),
                [format!("^[[{shape}")],
                "{shape}"
            );
        }
        assert!(shapes(
            b"\x1b[c\x1b[0c\x1b[0;1c\x1b[;1c\x1b[>c\x1b[>0c\x1b[>0;1c\x1b[=c\x1b[=0c\x1b[=0;1c\
              \x1b[g\x1b[0g\x1b[3g\x1b[3;5g"
        )
        .is_empty());
    }

    #[test]
    fn the_record_is_bounded_and_counts_the_rest() {
        let mut stream = Vec::new();
        for mode in 40..(40 + MAX_UNSUPPORTED as u16 + 5) {
            stream.extend_from_slice(format!("\x1b[{mode}h").as_bytes());
        }
        let parser = fed(&stream);
        assert_eq!(parser.callbacks().shapes().len(), MAX_UNSUPPORTED);
        assert_eq!(parser.callbacks().overflow(), 5);
    }

    /// The overflow counts distinct shapes, as its rustdoc says: a shape
    /// reported again, or reported once per declined parameter, counts
    /// once (#828).
    #[test]
    fn the_overflow_counts_each_shape_once() {
        let mut stream = Vec::new();
        for mode in 40..(40 + MAX_UNSUPPORTED as u16) {
            stream.extend_from_slice(format!("\x1b[{mode}h").as_bytes());
        }
        stream.extend_from_slice(b"\x1b[99h\x1b[99h\x1b[99h\x1b[51;53m");
        let parser = fed(&stream);
        assert_eq!(parser.callbacks().shapes().len(), MAX_UNSUPPORTED);
        assert_eq!(parser.callbacks().overflow(), 2);
    }

    /// Past the shapes it remembers, a shape counts each time, so the
    /// memory the record keeps stays bounded.
    #[test]
    fn the_overflow_remembers_a_bounded_number_of_shapes() {
        let mut stream = Vec::new();
        let distinct = MAX_UNSUPPORTED + MAX_OVERFLOW_TRACKED + 1;
        for mode in 0..distinct {
            stream.extend_from_slice(format!("\x1b[{}h", 1000 + mode).as_bytes());
        }
        let parser = fed(&stream);
        assert_eq!(parser.callbacks().overflow_seen.len(), MAX_OVERFLOW_TRACKED);
        assert_eq!(
            parser.callbacks().overflow(),
            (MAX_OVERFLOW_TRACKED + 1) as u64
        );
        // A shape remembered still counts once; one past the bound, again.
        let mut parser = parser;
        parser.process(b"\x1b[1032h");
        assert_eq!(
            parser.callbacks().overflow(),
            (MAX_OVERFLOW_TRACKED + 1) as u64
        );
        let last = format!("\x1b[{}h", 1000 + distinct - 1);
        parser.process(last.as_bytes());
        assert_eq!(
            parser.callbacks().overflow(),
            (MAX_OVERFLOW_TRACKED + 2) as u64
        );
    }

    #[test]
    fn a_visual_bell_and_a_resize_request_are_seen() {
        let parser = fed(b"\x1bg\x1b[8;10;40t");
        assert_eq!(parser.callbacks().visual_bells(), 1);
        assert_eq!(
            parser
                .callbacks()
                .shapes()
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            ["^[[8;10;40t"]
        );
        assert_eq!(
            parser.screen().size(),
            (super::super::vt100::nz(4), super::super::vt100::nz(20)),
            "the request is recorded, not honoured"
        );
    }

    #[test]
    fn osc_escapes_del_and_c1_controls_like_other_strings() {
        // vte drops C0 controls in an OSC but keeps DEL (0x7f) and UTF-8 C1
        // controls (U+0080..=U+009f), which would otherwise be printed raw (#1012).
        assert_eq!(
            shapes(b"\x1b]777;a\x7fb\xc2\x9bc\x07"),
            ["^[]777;a^?b\\x9bc"]
        );
        assert_eq!(string_shape(b'_', b"a\x7fb\xc2\x9bc", 6), "^[_a^?b\\x9bc");
    }
}
