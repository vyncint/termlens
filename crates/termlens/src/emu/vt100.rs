//! The `vt100`-crate backend. Public types never leak from here: every
//! snapshot converts vt100's grid into termlens's own [`Screen`].

use std::borrow::Cow;
use std::collections::VecDeque;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::picture::{Change, Picture, HOT_ROWS};
use super::seq::{Motion, SeqEvent, SeqTracker, SyncEdge, TabOp};
use super::shadow::{AttrShadow, ColorNormalizer};
use super::unhandled::{CutOsc, Unhandled};
use super::{Emulator, FrameSpan, InputModes, ModeState, MouseEncoding, Processed, Stop};
use crate::graphics::{
    kitty_cells, GraphicsAction, GraphicsPayload, GraphicsProtocol, GraphicsSeen, Placement,
    SixelExtent, HISTORY,
};
use crate::screen::{cursor_blinks, Cell, Color, MouseMode, RowLog, Screen, Style, TermState};
use crate::Graphics;

pub(crate) struct Vt100Emulator {
    /// Built with the callback set that records what vt100 could not
    /// render, so a snapshot can say so (`emu/unhandled.rs`).
    parser: ::vt100::Parser<Unhandled>,
    tracker: SeqTracker,
    /// Carries blink, conceal and strikethrough, which vt100 drops. See
    /// `emu/shadow.rs` for why this is a second parser rather than
    /// hand-rolled attribute tracking.
    shadow: AttrShadow,
    colors: ColorNormalizer,
    /// How many rows of history to retain (0 disables it entirely).
    scrollback_len: usize,
    /// When the current synchronized update began, stamped at the byte that
    /// opened it. `None` outside a frame.
    frame_started: Option<Instant>,
    /// How many synchronized updates the stream has begun, ever: see
    /// [`Emulator::updates_begun`].
    updates_begun: u64,
    /// The picture a stillness wait last looked at: see
    /// [`Emulator::keep_picture`].
    kept: Option<Picture>,
    /// The rows a difference from it was last found in, newest first, at
    /// most [`HOT_ROWS`]: kept cell by cell with each copy.
    hot_rows: Vec<u16>,
    /// Rows that have scrolled off the top, oldest first, as text.
    ///
    /// Materialized here — once per read that scrolled — rather than in
    /// `snapshot`, which runs far more often (every wait evaluation on a
    /// chatty stream). Kept in sealed chunks, so a snapshot shares it
    /// rather than copying an index of it: one refcount until the history
    /// next changes, one per chunk once it has (#856).
    history: RowLog<Arc<str>>,
    /// The same rows as cells, when the terminal was built to retain
    /// styles in history (#146); `None` otherwise, so a suite that never
    /// asks pays nothing. Kept in lockstep with `history`, one entry each.
    history_cells: Option<RowLog<Arc<[Cell]>>>,
    /// Rows of vt100's own scrollback already copied into `history`, so a
    /// read that scrolled nothing costs one length check.
    captured: usize,
    /// Set just before the byte that empties vt100's history — RIS, or ED 3
    /// on the main screen — so the capture that byte's feed runs starts the
    /// mark over instead of reading the shorter history as rows that came
    /// back onto the screen. See `capture_scrolled_rows`.
    history_reset: bool,
    /// Inline graphics payloads, oldest first, behind an `Arc` so a
    /// snapshot costs one refcount rather than a copy of every image.
    graphics: Arc<Vec<GraphicsPayload>>,
    /// For each payload in `graphics`, what its escape said of the images
    /// it concerns and the payload itself does not carry ([`Named`]). Kept
    /// in lockstep with `graphics`, one entry each, and so bounded by the
    /// same two bounds.
    graphics_named: VecDeque<Named>,
    /// How many images the stream has put on the screen, ever: part of what
    /// [`drawn`](Emulator::drawn) counts.
    images_shown: u64,
    /// Payload bytes currently retained, so eviction is a subtraction
    /// rather than a walk.
    graphics_bytes: usize,
    /// The retention budget, from `TerminalBuilder::capture_graphics`.
    capture: usize,
    /// The inline-graphics support the test declared, and its cell size:
    /// what decides whether, and how far, an image moves the cursor (#588).
    image_support: Graphics,
    cell_size: Option<(u16, u16)>,
    /// Bytes rewritten on their way to the parsers and not yet handed over.
    /// Empty except while a DEC Special Graphics set is invoked: a byte the
    /// set redefines reaches the grid as the glyph it draws, so the stream
    /// the parsers see is then no longer a sub-slice of the read. Kept
    /// between calls only for its allocation.
    staged: Vec<u8>,
    /// vt100's grids, main then alternate, whose origin mode a resize
    /// ended in the tracker and not yet in vt100, which is told with bytes
    /// and so only between sequences — see
    /// [`end_origin_mode`](Self::end_origin_mode).
    origin_owed: [bool; 2],
    /// Whether vt100's cursor is known not to be pending wrap once the
    /// read so far is fed: set by a carriage return and by a line feed or
    /// a backspace the emulator has settled, cleared by any other byte or
    /// feed. A line feed or a backspace is read against the grid, which
    /// splits the feed, only when this is clear (#814).
    wrap_settled: bool,
    /// Whether what the grid was fed last ends in a sequence that nobody
    /// carried out — see [`feed_end`](Self::feed_end).
    ends_unheeded: bool,
    /// The cursor save of each screen, main then alternate, as xterm keeps
    /// one per screen (`screen->sc[screen->whichBuf]`, cursor.c 419):
    /// vt100 keeps the position per grid but the rendition in one slot for
    /// both, and clears the alternate grid's position on `CSI ? 1049 h`
    /// (#819). `None` with nothing saved, which restores the defaults.
    saved: [Option<SavedCursor>; 2],
    /// What vt100's cursor save of each grid, main then alternate, held
    /// before the slot was lent to put the cursor pending wrap over a blank
    /// last column, which only `DECRC` does — see
    /// [`redraw_last_column`](Self::redraw_last_column) — or a save
    /// pending wrap that a resize cut (`pending_saves`). It goes back into
    /// the slot before anything reads it, and a save made since leaves
    /// nothing owed. A switch puts it back for the grid it leaves, so the
    /// grid behind the one on display is owed one only by a resize since.
    lent: [Option<LentSave>; 2],
    /// The row of the cursor save each grid's slot holds pending wrap, main
    /// then alternate, when termlens made it or saw it made: `DECSC` at a
    /// pending wrap, the save `DECSTR` or `CSI ? 1049 h` makes from one, or
    /// a save put back pending. vt100 holds it a column past the last,
    /// which its resize cuts to the last column, or leaves mid-row on a
    /// wider screen, so a `DECRC` after the resize put the cursor back with
    /// the wrap gone. xterm keeps the wrap flag in the save and restores it
    /// (`CursorRestoreFlags`, cursor.c 494), so a resize makes such a save
    /// owed instead (`lent`), pending at the new width, to go back so.
    pending_saves: [Option<u16>; 2],
}

/// A cursor save vt100 no longer holds, its slot lent to a pending wrap
/// or cut by a resize: what `DECSC` saved there, or a resize since made of
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LentSave {
    /// The position, its column one past the last for a pending wrap.
    at: (u16, u16),
    /// The origin mode, which vt100 saves with the position.
    origin: bool,
}

/// What a cursor save keeps that vt100 does not keep per screen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedCursor {
    /// The primary parser's rendition, as `attributes_formatted` writes it.
    primary: String,
    /// The shadow's, its carriers (`emu/shadow.rs`).
    shadow: String,
    /// Where vt100 saved the cursor: row and raw column, one past the last
    /// for a pending wrap. Read back only for the alternate screen, whose
    /// save vt100 forgets on the way in.
    at: (u16, u16),
    /// Whether the cursor was pending wrap, which xterm's save keeps
    /// (`CursorSave2`, cursor.c 408) whatever the width since: `at` holds
    /// the column past the last of the width at the save.
    pending: bool,
}

/// The images a logged kitty escape names, as its [`Placement`] carried
/// them: what a later `a=p` needs in order to find the image it places, or
/// to find that kitty no longer has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Named {
    /// The image ids a delete freed ([`Placement::forgets`]), so a later
    /// `a=p` of one is not sized from an image kitty has forgotten (#672).
    forgets: Option<(u32, u32)>,
    /// The image number the escape gave ([`Placement::number`]), 0 for
    /// none, so a later `a=p,I=` finds the newest image sent with it (#696).
    number: u32,
}

/// How far past an image the declared terminal moves the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageStep {
    /// kitty: the placement's size in cells.
    Kitty { cols: u32, rows: u32 },
    /// xterm's sixel: the text rows the image covers, those it covered at
    /// the last `-` in its data, and how many `-` that holds.
    Sixel { rows: u32, fed: u32, feeds: u32 },
}

impl Vt100Emulator {
    /// Open a frame at the byte that began its update: its clock starts,
    /// and it is counted, so the update it belongs to has a number.
    fn begin_frame(&mut self) {
        self.frame_started = Some(Instant::now());
        self.updates_begun += 1;
    }

    /// The cursor as a snapshot reports it: `(row, col, visible)`.
    fn picture_cursor(&self) -> (u16, u16, bool) {
        let (row, col) = self.cursor_position();
        (row, col, !self.parser.screen().hide_cursor())
    }

    /// Close out the frame that just ended: how long it ran between the
    /// application's own markers, and how much it drew.
    fn close_frame(&mut self) -> FrameSpan {
        let started = self.frame_started.take();
        debug_assert!(
            started.is_some(),
            "a frame only ends where a Begin was seen, so the start must exist"
        );
        FrameSpan {
            duration: started.map_or(Duration::ZERO, |at| at.elapsed()),
            printable: self.tracker.take_frame_printable(),
        }
    }

    pub(crate) fn new(
        rows: u16,
        cols: u16,
        scrollback_len: usize,
        capture: usize,
        styled_history: bool,
    ) -> Self {
        Self {
            parser: ::vt100::Parser::new_with_callbacks(
                nz(rows),
                nz(cols),
                scrollback_len,
                Unhandled::default(),
            ),
            tracker: SeqTracker::new(capture, rows, cols),
            // The shadow keeps the same history as the primary, styled or
            // not: a resize that makes the screen taller pulls rows back out
            // of history onto the grid, and the shadow's grid has to get the
            // same rows back to stay in lockstep.
            shadow: AttrShadow::new(rows, cols, scrollback_len),
            history_cells: styled_history.then(RowLog::default),
            colors: ColorNormalizer::new(),
            scrollback_len,
            frame_started: None,
            updates_begun: 0,
            kept: None,
            hot_rows: Vec::new(),
            history: RowLog::default(),
            captured: 0,
            history_reset: false,
            graphics: Arc::new(Vec::new()),
            graphics_named: VecDeque::new(),
            images_shown: 0,
            graphics_bytes: 0,
            capture,
            image_support: Graphics::None,
            cell_size: None,
            staged: Vec::new(),
            origin_owed: [false; 2],
            saved: [None, None],
            lent: [None, None],
            pending_saves: [None, None],
            wrap_settled: false,
            ends_unheeded: false,
        }
    }

    /// Simulate a terminal with `support` for inline graphics and cells of
    /// `cell_size` pixels: an image it places then moves the cursor as that
    /// terminal moves it. A terminal without the protocol ignores the
    /// escape and moves nothing — the default (#588).
    pub(crate) fn declare_graphics(&mut self, support: Graphics, cell_size: Option<(u16, u16)>) {
        self.image_support = support;
        self.cell_size = cell_size;
    }

    /// How far the declared terminal moves the cursor past `payload`, or
    /// `None` where it does not move it or the escape does not say.
    ///
    /// kitty moves it right by the placement's columns and down by its rows
    /// less one — onto the image's last row, one column past it — for a
    /// placement that asks (no `C=1`, nonzero `U=` or nonzero `P=`). xterm, with sixel
    /// scrolling on as it is by default, moves it down to the image's last
    /// text row and leaves the column. Each ignores the other's escape.
    fn image_step(&self, payload: &GraphicsPayload, placement: &Placement) -> Option<ImageStep> {
        match (self.image_support, payload.protocol()) {
            (Graphics::Kitty, GraphicsProtocol::Kitty) => {
                if !placement.moves {
                    return None;
                }
                let image = match payload.action() {
                    GraphicsAction::TransmitAndPlace => payload.size(),
                    // A placement of an image sent earlier: its size is that
                    // of the last transmission of that id still in the log.
                    // The last one, even when it declared no size: kitty
                    // replaces an image on retransmission (`handle_add_command`
                    // frees the existing image's resources), so the size of
                    // one sent before it describes nothing on screen (#626).
                    //
                    // Unless a delete that frees the image came after it.
                    // kitty has then forgotten the image, and refuses the
                    // placement ("Put command refers to non-existent image",
                    // `handle_put_command`): nothing is placed, so nothing
                    // moves — even with `c=` and `r=` given (#672). It was
                    // sized from the image kitty no longer has.
                    //
                    // The image is the one the id names, or, with no id, the
                    // newest one sent with the image number (`I=`): kitty's
                    // `handle_put_command` looks it up by `g->id` and
                    // otherwise by `img_by_client_number`. With neither,
                    // kitty places nothing ("Put graphics command without
                    // image id or number"), and zero is neither. A number
                    // was never looked up, so `a=p,I=` never moved (#696).
                    GraphicsAction::Place => {
                        let is_image = |earlier: &GraphicsPayload| {
                            earlier.protocol() == GraphicsProtocol::Kitty
                                && earlier.action().carries_image()
                        };
                        let mut log = self.graphics.iter().zip(&self.graphics_named).rev();
                        match (payload.id().filter(|&id| id != 0), placement.number) {
                            (Some(id), _) => {
                                let newest = log.find(|(earlier, named)| {
                                    named
                                        .forgets
                                        .is_some_and(|(first, last)| (first..=last).contains(&id))
                                        || (is_image(earlier) && earlier.id() == Some(id))
                                });
                                match newest {
                                    Some((_, named)) if named.forgets.is_some() => return None,
                                    Some((earlier, _)) => earlier.size(),
                                    None => None,
                                }
                            }
                            (None, 0) => return None,
                            (None, number) => log
                                .find(|(earlier, named)| {
                                    is_image(earlier) && named.number == number
                                })
                                .and_then(|(earlier, _)| earlier.size()),
                        }
                    }
                    _ => return None,
                };
                let (cols, rows) = kitty_cells(placement, image, self.cell_size)?;
                Some(ImageStep::Kitty { cols, rows })
            }
            (Graphics::Sixel, GraphicsProtocol::Sixel) => {
                let (_, cell_height) = self.cell_size.filter(|&(w, h)| w > 0 && h > 0)?;
                let SixelExtent { height, fed, feeds } = placement.sixel;
                let rows = |pixels: u32| pixels.div_ceil(u32::from(cell_height));
                (height > 0).then_some(ImageStep::Sixel {
                    rows: rows(height),
                    fed: rows(fed),
                    feeds,
                })
            }
            _ => None,
        }
    }

    /// Move the cursor past an image, as the declared terminal does (#588).
    fn move_past_image(&mut self, step: ImageStep) {
        match step {
            ImageStep::Kitty { cols, rows } => self.move_past_kitty(cols, rows),
            ImageStep::Sixel { rows, fed, feeds } => self.move_past_sixel(rows, fed, feeds),
        }
    }

    /// Move the cursor past a sixel as xterm does (`graphics_sixel.c`): to
    /// the last text row the image covers, in the column it is in, with the
    /// region scrolled to make room.
    ///
    /// xterm makes room twice (#929). At each `-`, `parse_sixel_char`
    /// scrolls until the text row *after* what the image covers by then is
    /// inside the region, and at the end `finished_parsing` scrolls until
    /// the image's last text row is. So an image that ends in the text row
    /// its last `-` left it in has the row below it free, and the cursor
    /// stops one row above the margin. A cursor below the region scrolls
    /// the region too, and ends inside it.
    ///
    /// No call of `xtermScroll` scrolls further than the region is tall,
    /// which holds the `-` back where the cursor is far below a short
    /// region. Counting them is exact for an image that paints every band:
    /// one that leaves more blank in a row than such a region is tall can
    /// scroll it a row further than xterm. No image scrolls further than
    /// the screen is tall, as no kitty image does: past that, every row
    /// pushed out is blank.
    ///
    /// The rows scrolled in are filled with the colours in force, as
    /// `xtermScroll` fills them and as a line feed's scroll is filled
    /// (#818).
    fn move_past_sixel(&mut self, rows: u32, fed: u32, feeds: u32) {
        let row = self.cursor_position().0;
        let (top, bottom) = (self.tracker.top_margin(), self.tracker.bottom_margin());
        // How far the row this many below the image's first is past the
        // margin.
        let past = |down: u32| i64::from(row) + i64::from(down) - i64::from(bottom);
        let held = i64::from(feeds) * i64::from(bottom - top + 1);
        let scroll = past(fed).min(held).max(past(rows - 1)).max(0);
        let screen_rows = i64::from(size(self.parser.screen()).0);
        for _ in 0..scroll.min(screen_rows) {
            self.feed(b"\x1b[S");
            self.fill_rows(bottom, bottom);
        }
        // `VPA`, which vt100 takes as an absolute row whatever the margins
        // and origin mode say, and which keeps the column, a pending wrap
        // included, as xterm keeps it. On a screen of one row there is no
        // row above the margin, and xterm leaves the cursor where it is.
        let last = (i64::from(row) + i64::from(rows) - 1 - scroll).max(0);
        if last != i64::from(row) {
            self.feed(format!("\x1b[{}d", last + 1).as_bytes());
        }
    }

    /// Move the cursor past a kitty placement: down to its last row — a line
    /// feed at a time, so the bottom margin scrolls and the rows it pushes
    /// out reach history as any other scroll does — then one column past its
    /// right edge, or to the start of the next row when that is past the
    /// screen's. No image scrolls further than the screen is tall, as
    /// kitty's `screen_scroll` caps it (`MIN(count, lines)`): past that
    /// every row it pushed out was blank. The cap is on the scroll, not on
    /// the line feeds, which first walk the cursor down to the margin:
    /// capped there, an image taller than the screen scrolled it by that
    /// walk too little (#765). kitty clears the rows its image scrolls in to
    /// the default (`INDEX_UP`), whatever colours are in force, as vt100
    /// leaves them.
    ///
    /// Past the bottom margin of a scroll region, kitty does not leave the
    /// cursor on the margin, as line feeds do: `screen_handle_graphics_command`
    /// moves it to the image's last row, scrolls the region by as many rows
    /// as that is past the margin, and then clamps the cursor to the screen —
    /// to the region only under origin mode, and only when the last row was
    /// inside it before the wrap to the next row. The protocol leaves the
    /// position open ("undefined, and up to implementations"); termlens
    /// follows kitty (#697). Not where the cursor starts below the region:
    /// kitty scrolls the region then too, which line feeds there do not do,
    /// and termlens keeps the line feeds.
    fn move_past_kitty(&mut self, cols: u32, rows: u32) {
        let (screen_rows, screen_cols) = size(self.parser.screen());
        let (row, col) = self.cursor_position();
        let across = u32::from(col).saturating_add(cols);
        let wrap = across >= u32::from(screen_cols);
        // Below the region the walk ends on the screen's last row, and no
        // line feed there scrolls.
        let walk = self.tracker.bottom_margin().saturating_sub(row);
        let down = (rows.saturating_sub(1) + u32::from(wrap))
            .min(u32::from(walk) + u32::from(screen_rows));
        let mut bytes = vec![b'\n'; down as usize];
        if wrap {
            bytes.push(b'\r');
        } else if across > u32::from(col) {
            bytes.extend_from_slice(format!("\x1b[{}C", across - u32::from(col)).as_bytes());
        }
        self.feed(&bytes);
        // Where kitty leaves it, clamped to the screen: the line feeds above
        // stopped short of it only by scrolling at the bottom margin, and
        // scrolled the region by exactly kitty's count.
        let last = u32::from(row).saturating_add(rows.saturating_sub(1));
        let kitty_row = (u32::from(row) + down).min(u32::from(screen_rows.saturating_sub(1)));
        let (fed_row, _) = self.cursor_position();
        let held_in_region = self.tracker.origin_mode() && u32::from(fed_row) == last;
        if u32::from(fed_row) < kitty_row && !held_in_region {
            // `VPA`, which vt100 takes as an absolute row whatever the
            // margins and origin mode say.
            self.feed(format!("\x1b[{}d", kitty_row + 1).as_bytes());
        }
    }

    /// Hand the grid the bytes the tracker has already scanned.
    ///
    /// The tracker runs a byte ahead of the parser so it can stop the read
    /// at a frame end or a query; everything else is fed in bulk. Splitting
    /// the feed is what lets a graphics payload be stamped with the cursor
    /// position as of its terminator rather than as of the whole read.
    fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // U+FFFD would be dropped on the way in — see `stand_in_for_replacement`.
        let bytes = stand_in_for_replacement(bytes);
        let normalized = self.colors.feed(&bytes);
        self.wrap_settled = false;
        // An SGR whose entry vt100 would write in another form than the
        // application's has the record told it at its final byte.
        let mut from = 0;
        for (fin, shape) in self.colors.take_written() {
            self.parser.process(&normalized[from..fin]);
            self.parser.callbacks_mut().expect_written(shape);
            self.feed_end(&normalized[fin..=fin]);
            self.parser.callbacks_mut().forget_written();
            from = fin + 1;
        }
        let rest = &normalized[from..];
        if !rest.is_empty() {
            // The last byte ends a sequence, but for ST, whose ESC ends the
            // string. The rewriters hand both on together.
            let end = if rest.ends_with(b"\x1b\\") { 2 } else { 1 };
            let (before, end) = rest.split_at(rest.len() - end);
            self.parser.process(before);
            self.feed_end(end);
        }
        // What the emulator told the record of a CSI this feed carried ends
        // here, taken or not.
        self.parser.callbacks_mut().settle();
        self.shadow.feed(&bytes);
        self.capture_scrolled_rows();
    }

    /// Feed the end of what the grid is fed, and note whether that put a
    /// sequence on record: then the stream ends in one that nobody carried
    /// out.
    fn feed_end(&mut self, end: &[u8]) {
        let reports = self.parser.callbacks().reports();
        self.parser.process(end);
        self.ends_unheeded = self.parser.callbacks().reports() > reports;
    }

    /// Hand the grid everything staged so far followed by `tail`, in order.
    ///
    /// The common case — nothing was rewritten — feeds `tail` straight
    /// through, so a stream that never designates a character set pays for
    /// none of this.
    fn feed_staged(&mut self, tail: &[u8]) {
        if self.staged.is_empty() {
            self.feed(tail);
            return;
        }
        let mut staged = std::mem::take(&mut self.staged);
        staged.extend_from_slice(tail);
        self.feed(&staged);
        staged.clear();
        self.staged = staged;
    }

    /// Carry out a tab-stop operation, given the bytes still owed to the
    /// grid: `before` is everything ahead of the one that completed the
    /// sequence, and `last` is that byte itself.
    ///
    /// Every one of the five is relative to the cursor column, so `before`
    /// has to reach the parser first — the position read otherwise belongs
    /// to wherever the last feed stopped, which on a chatty stream is an
    /// arbitrary number of characters back.
    ///
    /// The split is at the completing byte and not past it, which matters
    /// for plain `HT` alone: vt100 ignores the four escapes, but it acts on
    /// `HT`, so feeding that byte before the column is read would move the
    /// cursor to vt100's fixed eight and leave the computation working from
    /// the wrong base. Reading first is correct for all five, since no
    /// escape prefix moves the cursor either.
    ///
    /// The sequence is then fed rather than dropped. vt100 ignores `HTS`,
    /// `TBC`, `CHT` and `CBT` outright, and dropping a final byte would
    /// leave its parser sitting in a half-consumed escape that swallows
    /// whatever came next. `HT` it does act on, moving by its own fixed
    /// eight — which the `CHA` below then overrides, since `HT` draws
    /// nothing and only moves the cursor.
    fn apply_tabs(&mut self, op: TabOp, before: &[u8], last: &[u8]) {
        self.feed_staged(before);
        // vt100's raw column, which is past the last one at a pending wrap.
        let screen = self.parser.screen();
        let (col, cols) = (screen.cursor_position().1, size(screen).1);
        // At a pending wrap xterm's cursor is on the last column with the
        // wrap kept through all three tab motions: `TabToNextStop` and
        // `TabToPrevStop` (tabs.c) move it with `set_cur_col`, a plain
        // store that never resets the flag. A forward motion finds the
        // last column, where the cursor is, so nothing moves and the wrap
        // stays; vt100's own `HT` would cancel it, so that byte is not fed.
        // A back motion counts from the last column and lands on an
        // earlier one, where xterm keeps the wrap pending and vt100 cannot,
        // since its pending wrap is the column past the margin; the cursor
        // goes to the stop with no wrap pending (#814, LIMITATIONS).
        let pending = col >= cols;
        if pending && matches!(op, TabOp::Forward(_)) {
            if last != b"\t" {
                self.feed_staged(last);
            }
            return;
        }
        // `HTS` and `TBC` act on the cursor's column, which at a pending
        // wrap is the last one in xterm (`TabSet` and `TabClear` of
        // `cur_col`, charproc.c 5456 and 4301). Given vt100's column past
        // it, they set or cleared no stop, so a stop set there was missing
        // once the grid was widened, and one cleared there was kept.
        let col = col.min(cols - 1);
        let target = self.tracker.tab_op(op, col);
        self.feed_staged(last);
        if let Some(target) = target {
            // CHA counts from one. Both parsers are fed it, so the
            // attribute shadow moves with the primary grid and the two
            // stay the same shape — the invariant `snapshot` asserts.
            self.feed(format!("\x1b[{}G", target.saturating_add(1)).as_bytes());
        }
    }

    /// File a completed payload, stamped with where it landed.
    ///
    /// The position once the terminator has been consumed *is* the image's
    /// top-left corner: stamped before [`move_past_image`] moves the cursor
    /// on, as the declared terminal does. It is the one fact about an image
    /// that lives in the grid rather than in the payload, and the one an
    /// application gets wrong when a picture drifts out from under its own
    /// labels.
    ///
    /// [`move_past_image`]: Self::move_past_image
    fn record_graphics(&mut self, mut payload: GraphicsPayload, named: Named) {
        payload.place(self.cursor_position());
        let kept = payload.data().map_or(0, <[u8]>::len);
        let log = Arc::make_mut(&mut self.graphics);
        log.push(payload);
        self.graphics_named.push_back(named);
        self.graphics_bytes += kept;
        // Evict oldest-first, on both bounds. A snapshot already taken keeps
        // its own view: it holds an `Arc` to the vector as it stood.
        while log.len() > HISTORY || (self.graphics_bytes > self.capture && log.len() > 1) {
            let dropped = log.remove(0);
            self.graphics_named.pop_front();
            self.graphics_bytes -= dropped.data().map_or(0, <[u8]>::len);
        }
    }

    /// Carry out a completed payload: stamp it, file it, and move the cursor
    /// past it as the declared terminal does.
    fn place_graphics(&mut self, payload: GraphicsPayload, placement: &Placement) {
        self.images_shown += u64::from(placement.shows);
        // Sized before the payload joins the log, so a placement finds the
        // earlier transmission and not itself; moved after it is stamped, so
        // `at` is the top-left corner.
        let step = self.image_step(&payload, placement);
        let named = Named {
            forgets: placement.forgets,
            number: placement.number,
        };
        self.record_graphics(payload, named);
        if let Some(step) = step {
            self.move_past_image(step);
        }
    }

    /// Settle what `bytes[i]` does to the sequence it is in before the
    /// tracker steps it, which may leave that sequence, with the bytes from
    /// `fed` on not yet fed. Returns what is used after the step: the
    /// intermediates of a CSI vt100 would misread (#764), and the parameters
    /// left out of one (#827).
    ///
    /// Apart from `process`, which calls it only for the bytes
    /// [`SeqTracker::asks_before`] names: each question is a call in a debug
    /// build, and most bytes are text. Out of line, since inlined it made a
    /// release build 3 to 6% slower.
    #[inline(never)]
    fn before_step(
        &mut self,
        bytes: &[u8],
        i: usize,
        fed: &mut usize,
    ) -> (Option<[u8; 2]>, Option<u32>) {
        let byte = bytes[i];
        // The body of an OSC string past the tracker's bound is cut out
        // of what both parsers are fed, so neither holds more of it than
        // the tracker does (#694), and so is a 0x9C byte in a DCS, which
        // vte would end the DCS at and the tracker does not. Only the
        // first byte of a run feeds anything; the rest find nothing owed.
        if self.tracker.withholds(byte) {
            self.feed_staged(&bytes[*fed..i]);
            *fed = i + 1;
        }
        // What only the tracker reads of an `OSC` is told to the record
        // between the bytes before the one that ends the string and
        // that byte, which is where vte dispatches it: an `OSC` with
        // more parameters than vte keeps, which the tracker reads whole
        // (#762), and an `OSC 1`, whose icon name vt100 hands to the
        // callback that also gets the icon half of every `OSC 0` (#760).
        // The feed is split for those two alone.
        let (cut, icon_name) = self.tracker.osc_ending(byte).map_or((None, false), |osc| {
            (CutOsc::of(osc), osc.starts_with(b"1;"))
        });
        if cut.is_some() || icon_name {
            self.feed_staged(&bytes[*fed..i]);
            let record = self.parser.callbacks_mut();
            if let Some(cut) = cut {
                record.expect_cut_osc(cut);
            }
            if icon_name {
                record.expect_icon_name();
            }
            self.feed_staged(&bytes[i..=i]);
            *fed = i + 1;
        }
        // A DCS-class string this byte cuts short is put on record
        // between the bytes before it and what it goes on to do (#934).
        if self.tracker.cuts_string(byte) {
            self.feed_staged(&bytes[*fed..i]);
            *fed = i;
            self.record_string();
        }
        (
            self.tracker.misread_csi(byte),
            self.tracker.omitted_params(byte),
        )
    }

    /// Put the DCS-class string the tracker has just read, or is about to
    /// see cut short, on the record: nothing carried it out (#934). What
    /// came before it has been fed, so the record stays in stream order.
    fn record_string(&mut self) {
        let (introducer, head, len) = self.tracker.string_opening();
        self.parser
            .callbacks_mut()
            .record_string(introducer, head, len);
        // Until something else is fed.
        self.ends_unheeded = true;
    }

    /// Feed `before`, then `last` — the byte that completes RIS (`hard`) or
    /// ED 3 — on its own.
    ///
    /// Rows that scrolled since the last capture exist only in vt100's
    /// history, and the sequence is about to discard it. The feed is split
    /// at its final byte: everything before goes first — one write can carry
    /// lines and the reset together — and the capture that feed runs takes
    /// those rows. The final byte follows alone, and the capture its feed
    /// runs is told the history starts over (#391).
    ///
    /// The saved lines are the terminal's and not a screen's, so ED 3 on
    /// the alternate screen erases them too, as xterm's `do_erase_display`
    /// (util.c) does. vt100 empties the history of the grid on display, and
    /// the alternate grid never has one, so the main grid is put on display
    /// for it, as `set_size` puts it there for a resize (#954).
    fn feed_history_reset(&mut self, before: &[u8], last: &[u8], hard: bool) {
        self.feed_staged(before);
        if hard || !self.parser.screen().alternate_screen() {
            self.history_reset = true;
            self.feed(last);
            return;
        }
        self.feed(CSI_IGNORED);
        self.parser.process(SHOW_MAIN_GRID);
        self.shadow.feed_verbatim(SHOW_MAIN_GRID);
        // A resize inside a sequence leaves rows it pushed uncopied until
        // the main screen is read again, which is now.
        self.capture_scrolled_rows();
        self.history_reset = true;
        self.feed(b"\x1b[3J");
        self.parser.process(SHOW_ALTERNATE_GRID);
        self.shadow.feed_verbatim(SHOW_ALTERNATE_GRID);
    }

    /// Copy any rows that have scrolled off since the last call.
    ///
    /// vt100 models scrollback as a *stateful view*: `set_scrollback(n)`
    /// moves the offset so the same accessors read history rows. A
    /// `Screen` is an immutable snapshot and the whole crate's honesty
    /// rests on that, so the view is moved here — under `&mut self`, while
    /// bytes are being consumed — and always restored to 0 before anyone
    /// can observe the grid. No snapshot ever depends on parser state read
    /// later.
    fn capture_scrolled_rows(&mut self) {
        // The alternate screen's grid keeps no history, and every accessor
        // reads the grid on display: its length of zero is not the main
        // screen's history emptied. Reading it as that restarted the mark,
        // and leaving the alternate screen then copied the whole history a
        // second time (#576). The main screen's history waits, untouched,
        // until the main screen is back — and so does the count of the rows
        // a resize dropped from it meanwhile.
        if self.parser.screen().alternate_screen() {
            return;
        }
        let evicted = self.parser.callbacks_mut().take_evicted();
        let len = self.parser.screen().scrollback_len();
        // The rows dropped are the copied ones first. Any past those came
        // and went since the last capture, more in one feed than the history
        // has room for, so the copy only counts them: with `scrollback(0)`,
        // every row (#955).
        self.history
            .pass_over(evicted.saturating_sub(self.captured));

        // The copy's newest `captured` rows are the history vt100 held at
        // the last capture. Rows only scroll *into* it at the back, and
        // vt100 drops rows off the front — one for each it takes once the
        // history is at its bound, every one of them counted (see
        // `take_evicted`) — so the rows the copy and vt100 still share are
        // the `captured` less the dropped, and anything past them is new.
        // The length alone cannot say that: at the bound it stops changing
        // when rows scroll in, and reading the whole history again there,
        // as the copy used to, widened every row narrower than the screen
        // and cleared its wrap flag (#671).
        //
        // Two things shorten the history instead. RIS and ED 3 empty it,
        // while the rows already copied here survive: the mark starts over,
        // and the rows now at the front are read from the start (#391). A
        // resize that makes the screen taller pulls the newest rows back
        // out of history onto the grid (vt100 0.18, as xterm does): those
        // rows are on screen again, so they leave the copy too, newest
        // first. A resize applied while the alternate screen was up is
        // settled as it is made, with the main grid put on display for it
        // (#678); one that came inside a sequence is settled here, the
        // first time the main screen is read again, and the count tells the
        // two ends apart: a shorter screen that pushed a row and dropped
        // one at the bound, then a taller one that pulled the row back,
        // leaves the history one row shorter at the front.
        if std::mem::take(&mut self.history_reset) {
            self.captured = 0;
        }
        let kept = self.captured.saturating_sub(evicted);
        for _ in len..kept {
            self.history.pop_back();
            if let Some(cells) = &mut self.history_cells {
                cells.pop_back();
            }
        }
        self.copy_history(kept.min(len), len);
        self.captured = len;
    }

    /// Append vt100's history rows `from..len` to the copy, oldest first,
    /// and keep the copy within its bound.
    fn copy_history(&mut self, from: usize, len: usize) {
        if from >= len {
            return;
        }
        let (rows, _) = size(self.parser.screen());
        // At offset `k` the visible window starts at history row `len - k`,
        // so `set_scrollback(len - i)` puts history row `i` at the top and
        // the next `rows` rows follow. `Screen::rows` walks the window once,
        // which matters: `Screen::cell` is O(row) per lookup.
        let mut i = from;
        while i < len {
            // The shadow's view moves with the primary's, styled history or
            // not. Moving a view is not only a read in vt100: it widens the
            // history rows it shows to the screen's width, clearing their
            // wrap flags, so a view moved in one parser alone left the two
            // with different rows to pull back onto the grid (#620). Only
            // the rows being copied are ever in view, so a row is widened at
            // most once, as it is copied — and a row a resize pushed, which
            // is copied off the grid, never.
            self.parser.screen_mut().set_scrollback(len - i);
            self.shadow.set_scrollback(len - i);
            let take = (len - i).min(usize::from(rows));
            self.copy_top_rows(take);
            i += take;
        }
        self.parser.screen_mut().set_scrollback(0);
        self.shadow.set_scrollback(0);
    }

    /// Append the top `take` rows of the view on display to the copy, then
    /// trim the copy to its bound from the front.
    ///
    /// Each row is read whole, at the width it has — the width it was
    /// pushed at, or the screen's if that is wider — and never again: a
    /// history row a narrower screen later shows is not cut to fit it.
    fn copy_top_rows(&mut self, take: usize) {
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        for line in screen.rows(0, u16::MAX).take(take) {
            self.history
                .push_back(Arc::from(restore_replacement(line.trim_end()).as_ref()));
        }
        // Styled history: the same rows as cells, read off the shadow at
        // the same offset so blink, conceal and strikethrough come along —
        // the correspondence invariant extended from the grid to history.
        // Cell reads are O(row) each in vt100, so this is the cost the
        // builder's knob documents.
        if let Some(cells) = &mut self.history_cells {
            for row in 0..u16::try_from(take).unwrap_or(u16::MAX) {
                let mut converted: Vec<Cell> = Vec::with_capacity(usize::from(cols));
                // A row in view is at least as wide as the screen, and a
                // row pushed wider is as wide as it was.
                for col in
                    (0..=u16::MAX).take_while(|&col| col < cols || screen.cell(row, col).is_some())
                {
                    let mut cell = screen.cell(row, col).map_or_else(
                        || Cell::new(String::new(), Style::default(), false, false),
                        |cell| convert_cell(cell, self.shadow.cell(row, col)),
                    );
                    if col > 0 && cell.is_wide_continuation() {
                        if let Some(lead) = converted.last() {
                            cell = Cell::new(String::new(), *lead.style(), false, true);
                        }
                    }
                    converted.push(cell);
                }
                cells.push_back(converted.into());
            }
            while cells.len() > self.scrollback_len {
                cells.pop_front();
            }
        }
        while self.history.len() > self.scrollback_len {
            self.history.pop_front();
        }
    }

    /// Carry out the grid's half of `DECSTR`: [`SOFT_RESET_REPLAY`], then
    /// the cursor back where the reset found it. xterm's soft reset moves
    /// no cursor, but vt100 homes it on each margin and origin reset the
    /// replay makes, and the replay homes it once more to save it there.
    /// The move back is absolute, since origin mode is off by then.
    ///
    /// A cursor pending wrap goes back pending, since xterm's soft reset
    /// keeps its wrap flag. `CUP` cannot address the column past the
    /// margin, and moving back onto the last column made the next
    /// character overwrite it rather than start the next row (#753), so
    /// the last column is drawn again, which is the one way to put a
    /// cursor back there.
    ///
    /// The cursor the reset saves keeps the flag too: xterm's
    /// `CursorSave` records it and the reset zeroes only the saved row and
    /// column, so a `DECRC` after it puts back a pending wrap at the
    /// top-left, and the next character starts the second row (#803).
    /// vt100 keeps a pending wrap only as the column past the last, so the
    /// save is made again at the end of the top row, pending there (see
    /// [`save_pending_at`](Self::save_pending_at)): the next character
    /// starts the second row as in xterm. What a restore leaves differs
    /// from xterm only for a motion or a report before the next character,
    /// which starts from the end of the top row, not its start. The cursor
    /// then goes back to its own row by `VPA`, which keeps the column past
    /// the last and so the wrap, whatever that row's last column holds. A
    /// resize keeps that save pending (see `pending_saves`): xterm's
    /// resize leaves the save and its flag alone.
    ///
    /// Returns whether the save is pending wrap.
    fn soft_reset(&mut self) -> bool {
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        let (_, cols) = size(screen);
        let grid = usize::from(screen.alternate_screen());
        self.feed(SOFT_RESET_REPLAY);
        // The replay saved over the slot, so no save is owed for it.
        self.lent[grid] = None;
        let pending = col >= cols;
        if pending {
            self.save_pending_at(0);
            self.feed(format!("\x1b8\x1b[{}d", row + 1).as_bytes());
        } else {
            self.feed(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
        }
        self.pending_saves[grid] = pending.then_some(0);
        pending
    }

    /// End origin mode in the vt100 grids a resize ended it on in the
    /// tracker, as xterm's `ScreenResize` does (#826), and leave each
    /// cursor where it was: vt100 homes the cursor when origin mode is
    /// reset, and xterm's resize moves none. A grid behind the one on
    /// display is put on display for it, as [`set_size`] does for the
    /// resize itself.
    ///
    /// The reset is bytes, so it waits while the stream is inside a
    /// sequence, which it would break, and is carried out where that
    /// sequence ends: the next byte it could change the meaning of is one
    /// after it.
    ///
    /// [`set_size`]: Emulator::set_size
    fn end_origin_mode(&mut self) {
        if self.origin_owed == [false; 2] || self.tracker.mid_sequence() {
            return;
        }
        let owed = std::mem::take(&mut self.origin_owed);
        let alternate = self.parser.screen().alternate_screen();
        for (grid_is_alternate, owed) in [(false, owed[0]), (true, owed[1])] {
            if !owed {
                continue;
            }
            let behind = grid_is_alternate != alternate;
            let (show, hide) = if grid_is_alternate {
                (SHOW_ALTERNATE_GRID, SHOW_MAIN_GRID)
            } else {
                (SHOW_MAIN_GRID, SHOW_ALTERNATE_GRID)
            };
            if behind {
                self.parser.process(show);
                self.shadow.feed_verbatim(show);
            }
            let (row, col) = self.parser.screen().cursor_position();
            self.feed(b"\x1b[?6l");
            self.put_cursor_back(row, col);
            if behind {
                self.parser.process(hide);
                self.shadow.feed_verbatim(hide);
            }
        }
    }

    /// Move the cursor to `row`, `col` of the grid on display, a column
    /// past the last included, with origin mode off. `CUP` cannot address
    /// the column past the margin, where vt100 keeps a cursor pending
    /// wrap, so for that one the last column is drawn again, which is the
    /// one way to put a cursor back there (#753).
    fn put_cursor_back(&mut self, row: u16, col: u16) {
        let (_, cols) = size(self.parser.screen());
        if col < cols {
            self.feed(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
        } else {
            self.feed(format!("\x1b[{}d", row + 1).as_bytes());
            self.redraw_last_column(row);
        }
    }

    /// The cursor as a snapshot should report it: a column pending wrap
    /// sits one past the last cell inside the backend, and no terminal
    /// reports a column its own width does not have (#401). Clamping here
    /// keeps the snapshot, the cursor-position report and a graphics
    /// placement agreeing with the grid they describe. Tab stops read the
    /// raw column instead — see `apply_tabs`.
    fn cursor_position(&self) -> (u16, u16) {
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        (row, col.min(size(screen).1.saturating_sub(1)))
    }

    /// Copy the rows a resize to `rows` is about to push into history, off
    /// the grid, before they get there.
    ///
    /// vt100 pushes the top rows of a shorter screen into history at the
    /// width they have, and a wider screen leaves them that width; reading
    /// them out of history afterwards would widen them and clear their wrap
    /// flags (#620). On the grid they can be read as they are. How many
    /// rows go is vt100's own rule — the rows below the cursor are dropped
    /// first, and only the rest of the shortfall is pushed — and the mark
    /// is moved past them, so the capture after the resize finds them
    /// already copied. While the alternate screen is up, the main grid is
    /// put on display for the resize when it can be (see `set_size`);
    /// otherwise it is hidden, and the resize is left to the capture that
    /// runs once it is down.
    fn copy_rows_a_resize_pushes(&mut self, rows: u16) {
        let (old_rows, _) = size(self.parser.screen());
        if self.scrollback_len == 0 || self.parser.screen().alternate_screen() || rows >= old_rows {
            return;
        }
        // Every feed ends in a capture, so this finds nothing to do; it is
        // what lets the mark below count on the copy being current.
        self.capture_scrolled_rows();
        let screen = self.parser.screen();
        let below = old_rows - screen.cursor_position().0 - 1;
        let pushed = (old_rows - rows).saturating_sub(below);
        if pushed > 0 {
            self.copy_top_rows(usize::from(pushed));
            self.captured += usize::from(pushed);
        }
    }

    /// Feed an emoji-presentation selector (U+FE0F) at the live cursor.
    ///
    /// The selector joins the cell before the cursor, and when that makes
    /// the cell two columns wide vt100 widens it in place — or, when the
    /// cell is the last column's, moves it to the start of the next row,
    /// as xterm does. Two cases are not left to vt100:
    ///
    /// - The last column's, always. vt100 0.18.1 takes the cell to move
    ///   *before* the row scrolls, so at the bottom margin it moves the
    ///   blank cell of the new row and leaves the real one wide in the last
    ///   column of the row above, with no second column; the next write
    ///   over it panics inside vt100 (#619). The move is written out
    ///   instead, in steps vt100 gets right: erase the cell, line feed —
    ///   which scrolls exactly where the wrap would have — and draw the
    ///   cell again at the start of the row. That is vt100's own result
    ///   for a row that does not scroll, the row above left unwrapped
    ///   included.
    /// - Insert mode, which reserves the column the widening takes.
    fn draw_selector(&mut self) {
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        let (row, col) = screen.cursor_position();
        // vt100's base cell: the one before the cursor, or the first half of
        // a wide character whose second half that is.
        let base = match col.checked_sub(1) {
            Some(prev)
                if prev > 0
                    && screen
                        .cell(row, prev)
                        .is_some_and(::vt100::Cell::is_wide_continuation) =>
            {
                Some(prev - 1)
            }
            prev => prev,
        };
        let widened = base
            .and_then(|base| screen.cell(row, base))
            .filter(|cell| !cell.is_wide())
            .map(|cell| cell.contents().to_owned())
            .filter(|contents| widens(contents));
        let insert = self.tracker.insert_mode();
        match widened {
            Some(contents) if col >= cols => {
                self.feed(format!("\x1b[{cols}G\x1b[X\n\x1b[1G").as_bytes());
                if insert {
                    self.insert_blanks(2);
                }
                self.feed(format!("{contents}{}", crate::width::VS16).as_bytes());
            }
            Some(_) if insert => {
                self.insert_blanks(1);
                self.feed(VS16_BYTES);
            }
            _ => self.feed(VS16_BYTES),
        }
    }

    /// Insert `n` blank columns at the cursor, as insert mode reserves
    /// them, with the `ICH` vt100 dispatches, which leaves the cursor where
    /// it is: off a pending wrap, as every reservation is made.
    ///
    /// A wide character the insert pushes across the right margin is
    /// erased first, both halves, in the colours in force, as xterm's
    /// `InsertChar` repairs "the text which will be shifted into the
    /// right-margin" (util.c 1935-1952) before every character insert mode
    /// draws: vt100's `Row::insert` left the half that stays a blank in
    /// the character's own attributes — see
    /// [`pushed_past_margin`].
    fn insert_blanks(&mut self, n: usize) {
        let n = u16::try_from(n).unwrap_or(u16::MAX);
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        if let Some(first) = pushed_past_margin(screen, row, col, n) {
            self.erase_wide(first);
            self.feed(format!("\x1b[{}G", col + 1).as_bytes());
        }
        self.feed(format!("\x1b[{n}@").as_bytes());
    }

    /// Before a character `width` columns wide is drawn with the cursor on
    /// the second half of a wide character, erase the character, both
    /// halves, in the colours in force, and put the cursor back. xterm's
    /// `WriteText` "fill[s] the rest of it with blanks" (`DamagedCurCells`
    /// and `ClearInLine`, util.c 1563-1572), in the colours alone, as every
    /// erase; vt100's `text_cleanup` blanked the first half in the
    /// character's own attributes, so `CSI 7 m` `東` `CSI 0 m` `CSI 2 G` `X`
    /// left a reverse blank before the `X`. The half the cursor is on is
    /// drawn over.
    ///
    /// A wide character with one column left is not drawn there: xterm's
    /// `dotext` wraps it before it calls `WriteText`, and vt100 wraps it
    /// too, so it splits nothing (#911).
    ///
    /// Nothing here ends the row's soft wrap in xterm, where only the
    /// erases an application asks for do. vt100 ends it for any erase that
    /// takes in the last column, so of a character that ends the row the
    /// first half is drawn over with a space, which leaves no wide
    /// character, and that one column erased (#915).
    fn erase_split_wide(&mut self, width: usize) {
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        let (row, col) = screen.cursor_position();
        if col == 0
            || usize::from(col) + width > usize::from(cols)
            || !screen
                .cell(row, col)
                .is_some_and(::vt100::Cell::is_wide_continuation)
        {
            return;
        }
        if col == cols - 1 {
            self.feed(format!("\x1b[{col}G \x1b[{col}G").as_bytes());
            self.in_colours("\x1b[X");
        } else {
            self.erase_wide(col - 1);
        }
        self.feed(format!("\x1b[{}G", col + 1).as_bytes());
    }

    /// Erase the wide character whose first half is column `first` of the
    /// cursor's row, both halves, in the colours in force alone, as
    /// xterm's `ClearInLine2` clears through `ClearCells` (#817). The
    /// cursor is left on `first`.
    fn erase_wide(&mut self, first: u16) {
        self.feed(format!("\x1b[{}G\x1b[2X", first + 1).as_bytes());
        self.erase_in_colours("\x1b[2X");
    }

    /// Make room, in insert mode, for the characters starting at `text`
    /// that the cursor's row takes as it stands, and return how many bytes
    /// of `text` that covers.
    ///
    /// vt100 does not model IRM, so the room is reserved with the `ICH` it
    /// does dispatch, sized in the columns the grid gives each character —
    /// its own layout, which no `unicode-width` measure is (#580). A
    /// reservation per character is what a terminal does, and one for a
    /// run of them that fits on the row is the same reservation made once.
    /// So the run stops where a character would wrap, and at a selector,
    /// which widens the character before it and reserves for itself (see
    /// `draw_selector`). A character that wraps is reserved for on the row
    /// it lands on — see `reserve_after_wrap` — so the result no longer
    /// depends on whether the PTY delivered the run whole (#624).
    fn reserve_insert(&mut self, text: &[u8]) -> usize {
        let run = &text[..text
            .iter()
            .position(|&b| !is_printable(b))
            .unwrap_or(text.len())];
        let run = match std::str::from_utf8(run) {
            Ok(run) => run,
            Err(e) => std::str::from_utf8(&run[..e.valid_up_to()]).unwrap_or_default(),
        };
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        let (row, col) = screen.cursor_position();
        let room = usize::from(cols.saturating_sub(col));
        let mut width = 0;
        let mut end = 0;
        for (at, c) in run.char_indices() {
            if c == crate::width::VS16 && at > 0 {
                break;
            }
            // A character wider than the screen is not drawn at all.
            let w = crate::width::char_columns(c)
                .filter(|&w| w <= usize::from(cols))
                .unwrap_or(0);
            if w > 0 && width + w > room {
                if at == 0 {
                    self.reserve_after_wrap(w, row, col);
                    return c.len_utf8();
                }
                break;
            }
            width += w;
            end = at + c.len_utf8();
        }
        if width > 0 {
            self.insert_blanks(width);
        }
        // Never zero, so the caller always moves on: a byte that is not
        // UTF-8 cannot reach here past the reader's sanitizer, but if one
        // did it would be fed as it always was.
        end.max(1)
    }

    /// Reserve `width` columns for a character that wraps from `(row, col)`
    /// onto the next row, where xterm inserts it: that row's text moves
    /// right as any other row's does (#624).
    ///
    /// The wrap is vt100's: it scrolls, or not, and marks the row wrapped.
    /// The reservation is made first, on the row the wrap lands on, and the
    /// cursor put back where it was. A cursor down finds that row — it
    /// stops where the wrap's line feed would scroll, and there the row the
    /// character lands on is a new, blank one with nothing to move. A
    /// cursor pending wrap cannot be put back by a cursor movement, only by
    /// drawing the last column again, which is redrawn as it stands.
    fn reserve_after_wrap(&mut self, width: usize, row: u16, col: u16) {
        self.feed(b"\x1b[B");
        if self.parser.screen().cursor_position().0 == row {
            return;
        }
        self.feed(b"\x1b[1G");
        self.insert_blanks(width);
        self.feed(format!("\x1b[{}d", row + 1).as_bytes());
        let (_, cols) = size(self.parser.screen());
        if col < cols {
            self.feed(format!("\x1b[{}G", col + 1).as_bytes());
        } else {
            self.redraw_last_column(row);
        }
    }

    /// Draw `glyph` `count` times at the cursor, as `REP` does, in the
    /// attributes in force: both parsers are fed the run, so the shadow
    /// carries them as well.
    ///
    /// `REP` repeats what was printed just before it, so the cursor stands
    /// on a wide character's second half only when a control inside the
    /// sequence moved it there. The first repeat then erases the character
    /// it splits, as any character drawn there does (#930).
    fn draw_repeated(&mut self, glyph: char, count: u16) {
        if self.tracker.split_check_due() {
            if let Some(width) = crate::width::char_columns(glyph) {
                self.erase_split_wide(width);
            }
        }
        let mut one = [0; 4];
        let run = glyph.encode_utf8(&mut one).repeat(usize::from(count));
        self.feed(run.as_bytes());
    }

    /// Draw the last column of `row` again, as it stands, leaving the cursor
    /// pending wrap after it — the one way to put a cursor back there but
    /// `DECRC`. The cursor is on `row` already.
    ///
    /// The cell is drawn in its own attributes, which the two parsers hold
    /// differently: the shadow's bold, italic and underline are the
    /// primary's blink, conceal and strikethrough (`emu/shadow.rs`). So each
    /// parser is handed its own SGR, then its own current attributes back.
    ///
    /// An empty last column — erased while the cursor stood past it, or
    /// cut by a resize — cannot be drawn again, and the cursor is put back
    /// by `DECRC` instead: the cursor is saved past a stand-in drawn there,
    /// which is erased again, and restored (`save_pending_over_blank`).
    /// That lends vt100's cursor save to the wrap, so what the save held is
    /// read first and kept in `lent`, to go back before anything reads it
    /// (`repay_lent_save`). Leaving the cursor at the start of the next row
    /// instead, as before, put the next character there with no scroll at
    /// the bottom margin, over the row's first column, where xterm wraps,
    /// scrolls, and draws it on a new row; and it put a motion or a report
    /// a row down. vt100 marks no wrap past an empty column, as before.
    fn redraw_last_column(&mut self, row: u16) {
        let screen = self.parser.screen();
        let Some((col, cell)) = last_drawn(screen, row) else {
            self.lend_save();
            self.save_pending_over_blank(row);
            self.feed(b"\x1b8");
            return;
        };
        let at = format!("\x1b[{}G", col + 1);
        let contents = cell.contents().to_owned();
        let primary = format!(
            "{at}{}{contents}{}",
            primary_sgr(cell),
            screen.attributes_formatted()
        );
        let shadow = self.shadow.redraw(row, col, &at, &contents);
        self.parser.process(primary.as_bytes());
        self.shadow.feed_verbatim(shadow.as_bytes());
    }

    /// Save the cursor pending wrap at the end of `row`, whose last column
    /// is blank, into vt100's cursor save of the grid on display, under
    /// the origin mode in force, and leave the cursor on that column with
    /// no wrap pending.
    ///
    /// vt100 keeps a pending wrap as the column past the last, which a
    /// cursor reaches by drawing the last column or by `DECRC`. So a
    /// stand-in is drawn there and the cursor saved past it, and the
    /// stand-in is erased again in the blank's own attributes, each parser
    /// in its own, as [`redraw_last_column`](Self::redraw_last_column)
    /// draws: the row is as it was, and its wrap flag too, which an empty
    /// last column never has set.
    fn save_pending_over_blank(&mut self, row: u16) {
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        let at = format!("\x1b[{cols}G");
        let blank = screen
            .cell(row, cols - 1)
            .map_or_else(|| String::from("\x1b[0m"), primary_sgr);
        let primary = format!("{at}{blank}\x1b[X{}", screen.attributes_formatted());
        let shadow = self.shadow.redraw(row, cols - 1, &at, "\x1b[X");
        self.feed(format!("\x1b[{}d{at} \x1b7", row + 1).as_bytes());
        self.parser.process(primary.as_bytes());
        self.shadow.feed_verbatim(shadow.as_bytes());
    }

    /// Save the cursor pending wrap at the end of `row` into vt100's cursor
    /// save of the grid on display, under the origin mode in force, the
    /// last column drawn again or stood in for (see
    /// [`save_pending_over_blank`](Self::save_pending_over_blank)). The
    /// cursor is left on `row`, past the last column or on it.
    fn save_pending_at(&mut self, row: u16) {
        if last_drawn(self.parser.screen(), row).is_some() {
            self.feed(format!("\x1b[{}d", row + 1).as_bytes());
            self.redraw_last_column(row);
            self.feed(b"\x1b7");
        } else {
            self.save_pending_over_blank(row);
        }
    }

    /// Keep what vt100's cursor save of the grid on display holds in
    /// `lent`, before the slot is lent to a pending wrap: `DECRC` reads it,
    /// putting the cursor on the saved position and setting the saved
    /// rendition and origin mode, which are then handed back. The origin
    /// mode saved is the tracker's, which follows vt100's. A save kept
    /// already is not read again: the slot holds a stand-in since.
    fn lend_save(&mut self) {
        let screen = self.parser.screen();
        let grid = usize::from(screen.alternate_screen());
        if self.lent[grid].is_some() {
            return;
        }
        let primary = screen.attributes_formatted();
        let shadow = self.shadow.attributes();
        self.feed(b"\x1b8");
        self.lent[grid] = Some(LentSave {
            at: self.parser.screen().cursor_position(),
            origin: self.tracker.saved_origin(),
        });
        // A save pending wrap is kept here now, a column past the last.
        self.pending_saves[grid] = None;
        self.parser.process(primary.as_bytes());
        self.shadow.feed_verbatim(shadow.as_bytes());
        self.feed(decom(self.tracker.origin_mode()));
    }

    /// Put back into vt100's cursor save of the grid on display what
    /// `lent` kept for it, and return whether anything was owed. The
    /// cursor is left where `DECRC` from that save puts it, in the origin
    /// mode it holds; the rendition is the caller's to set.
    fn repay_lent_save(&mut self) -> bool {
        let grid = usize::from(self.parser.screen().alternate_screen());
        let Some(LentSave {
            at: (row, col),
            origin,
        }) = self.lent[grid].take()
        else {
            return false;
        };
        let (_, cols) = size(self.parser.screen());
        self.feed(decom(origin));
        if col < cols {
            self.move_to(row, col);
            self.feed(b"\x1b7");
            self.pending_saves[grid] = None;
        } else {
            self.save_pending_at(row);
            self.feed(b"\x1b8");
            self.pending_saves[grid] = Some(row);
        }
        true
    }

    /// Move what the cursor save of `grid`, 0 for the main grid and 1 for
    /// the alternate one, holds or is owed across a resize from `old` to
    /// `new` (rows, columns), given the rows that grid's cursor moved from
    /// and to, or `None` when they could not be read.
    ///
    /// vt100's resize moves the save in the slot with the cursor, and onto
    /// the last column at most. A save owed for a lent slot moves the same
    /// way (see `lent`), and so does a save pending wrap that the slot
    /// holds (`pending_saves`), but for its column: vt100 cut it to the
    /// last column, or left it mid-row on a wider screen, so a `DECRC`
    /// after the resize put the cursor back with the wrap gone. xterm's
    /// save keeps the wrap flag, which its restore puts back
    /// (`CursorRestoreFlags`, cursor.c 494), so such a save is made owed
    /// instead, pending at the new width, to go back so before anything
    /// reads the slot ([`repay_lent_save`](Self::repay_lent_save)).
    ///
    /// Inside a sequence the rows of a grid behind the one on display
    /// cannot be read, and its save keeps its row, brought inside the
    /// grid. That is where xterm keeps its own, but for the main screen's
    /// save behind the alternate one, which it moves down by the rows a
    /// taller screen pulls back out of history (`AdjustSavedCursor`,
    /// cursor.c 380-392).
    fn resize_save(
        &mut self,
        grid: usize,
        old: (u16, u16),
        new: (u16, u16),
        moved: Option<(u16, u16)>,
    ) {
        if old == new {
            return;
        }
        let moved = moved.unwrap_or_default();
        if let Some(lent) = self.lent[grid].as_mut() {
            lent.at = resized_save(lent.at, old, new, moved);
        } else if let Some(row) = self.pending_saves[grid].take() {
            self.lent[grid] = Some(LentSave {
                at: resized_save((row, old.1), old, new, moved),
                origin: self.tracker.saved_origin_of(grid),
            });
        }
    }

    /// The cursor row of the alternate grid while the main one is on
    /// display: the alternate grid is put on display to be read, and
    /// hidden again.
    fn alternate_cursor_row(&mut self) -> u16 {
        self.parser.process(SHOW_ALTERNATE_GRID);
        self.shadow.feed_verbatim(SHOW_ALTERNATE_GRID);
        let row = self.parser.screen().cursor_position().0;
        self.parser.process(SHOW_MAIN_GRID);
        self.shadow.feed_verbatim(SHOW_MAIN_GRID);
        row
    }

    /// Settle what `lent` keeps once a switch of screens is carried out,
    /// given whether the alternate screen was up before it and whether the
    /// list reset its modes.
    ///
    /// A save made since a slot was lent leaves nothing owed for it: the
    /// set of `1049` saves the cursor over the slot of the screen it is
    /// written on, or over the alternate screen's when the list names `47`
    /// first, and [`enter_1049`](Self::enter_1049) saves the alternate
    /// screen's again. The reset of `1049` restores from the main screen's
    /// slot: when that is owed a save, what vt100 restored is a stand-in,
    /// or a save pending wrap a resize cut, and the cursor goes where the
    /// save owed puts it, and home again when the list names `6` after it,
    /// as vt100 does. And the screen behind the one on display after the
    /// switch is owed nothing more, whether the switch left it or not: it
    /// is put on display for its save to go back, and its cursor back on
    /// its row, all a resize of it reads, as
    /// [`end_origin_mode`](Self::end_origin_mode) puts a grid behind on
    /// display.
    fn settle_lent_saves(&mut self, was_alternate: bool, leaving: bool) {
        let alternate = self.parser.screen().alternate_screen();
        if self.tracker.named_1049() {
            if !leaving {
                self.lent[1] = None;
                if !was_alternate && !self.tracker.names_47_before_1049() {
                    self.lent[0] = None;
                }
            } else if !alternate && self.repay_lent_save() && self.tracker.names_6_after_1049() {
                self.feed(b"\x1b[?6l");
            }
        }
        let behind = usize::from(!alternate);
        if self.lent[behind].is_none() {
            return;
        }
        let (show, hide) = if alternate {
            (SHOW_MAIN_GRID, SHOW_ALTERNATE_GRID)
        } else {
            (SHOW_ALTERNATE_GRID, SHOW_MAIN_GRID)
        };
        self.parser.process(show);
        self.shadow.feed_verbatim(show);
        let row = self.parser.screen().cursor_position().0;
        self.repay_lent_save();
        self.feed(format!("\x1b[{}d", row + 1).as_bytes());
        self.parser.process(hide);
        self.shadow.feed_verbatim(hide);
    }

    /// Carry `erase` out again, from where the erase just carried out left
    /// the cursor, in the colours in force alone, when more than colours is
    /// in force.
    ///
    /// xterm's `ClearCells` gives what it clears `TERM_COLOR_FLAGS`, the
    /// colours and nothing else (screen.c 863), and every erase goes
    /// through it; vt100's `Cell::clear` stores the whole rendition, and
    /// the shadow did the same with its carriers, so `CSI 7m title CSI K`
    /// read as a reverse bar across the row (#817). The erase is carried
    /// out again rather than ahead of time because only its final byte
    /// says it is one, and by then the parsers may be inside it. The
    /// second pass clears what the first did: the cursor is where the
    /// first left it, or, from a pending wrap, on the last column, where
    /// the settling `ECH` cleared the one cell more. Each parser is handed
    /// its own SGR, as in [`redraw_last_column`](Self::redraw_last_column),
    /// then its own attributes back.
    fn erase_in_colours(&mut self, erase: &str) {
        let screen = self.parser.screen();
        let more_than_colours = screen.bold()
            || screen.dim()
            || screen.italic()
            || screen.underline()
            || screen.inverse();
        if more_than_colours || self.shadow.has_attributes() {
            self.in_colours(erase);
        }
    }

    /// Carry out `ops` in each parser, the primary in the colours in force
    /// alone and the shadow with no carrier, then hand each its own
    /// attributes back. `ops` must be complete sequences that draw no
    /// character, so they shape both grids alike.
    fn in_colours(&mut self, ops: &str) {
        let screen = self.parser.screen();
        let primary = format!(
            "{}{ops}{}",
            colours_sgr(screen.fgcolor(), screen.bgcolor()),
            screen.attributes_formatted()
        );
        self.parser.process(primary.as_bytes());
        self.shadow.run_plain(ops);
    }

    /// What a cursor save now keeps that vt100 does not keep per screen:
    /// both parsers' renditions, and where the cursor is.
    fn cursor_save(&self) -> SavedCursor {
        let screen = self.parser.screen();
        let at = screen.cursor_position();
        SavedCursor {
            primary: screen.attributes_formatted(),
            shadow: self.shadow.attributes(),
            at,
            pending: at.1 >= size(screen).1,
        }
    }

    /// Hand each parser the rendition the screen on display saved, or the
    /// defaults with nothing saved, as xterm restores from a zeroed save,
    /// over what vt100 restored from the slot it shares between screens
    /// (#819). Called after the restore, which moved the cursor already.
    fn restore_rendition(&mut self) {
        let screen = usize::from(self.parser.screen().alternate_screen());
        let (primary, shadow) = self.saved[screen]
            .as_ref()
            .map_or(("\x1b[0m", "\x1b[0m"), |saved| {
                (saved.primary.as_str(), saved.shadow.as_str())
            });
        self.parser.process(primary.as_bytes());
        self.shadow.feed_verbatim(shadow.as_bytes());
    }

    /// Keep a cursor `DECRC` just restored under origin mode above the
    /// bottom margin, as xterm's restore does: `CursorRestoreFlags` puts
    /// the cursor back through `CursorSet` with the restored flags, which
    /// under `ORIGIN` clamp the row to `bot_marg` and only from below, so a
    /// row saved above the region stays (cursor.c 484-494 and 86-91). The
    /// wrap flag goes back after it, so a pending wrap stays pending on the
    /// margin, which `VPA` keeps. vt100 restored the row as it was saved,
    /// below a region set since (#892).
    fn keep_restored_cursor_in_region(&mut self) {
        let row = self.parser.screen().cursor_position().0;
        let bottom = self.tracker.bottom_margin();
        if self.tracker.origin_mode() && row > bottom {
            self.feed(format!("\x1b[{}d", bottom + 1).as_bytes());
        }
    }

    /// Settle a `CSI ? 1049 h` just carried out, given the screen it was
    /// written on and what a save held just before it. vt100 saved the
    /// cursor before it switched, into the slot it shares, so `save` goes
    /// into the slot of the screen it was written on, as xterm's
    /// `CursorSave` does. And vt100 cleared the alternate grid, saved
    /// position with it, where xterm's `ToAlternate` leaves the alternate
    /// screen's save alone, so the position that screen saved last is
    /// saved there again: the cursor is put on it, saved, and put back. A
    /// position a resize has since cut is brought inside the grid, onto
    /// the last column at most, where xterm's `CursorSet` brings back the
    /// `sc[1]` its resize leaves alone (cursor.c 484-494). Brought to the
    /// column past the last, where vt100 keeps a pending wrap, a save made
    /// with no wrap pending was made pending, and the next character after
    /// a `DECRC` started the next row.
    ///
    /// A pending wrap is saved as one, though the grid was just cleared and
    /// its last column is blank: drawing the last column again found
    /// nothing to draw and saved the start of the next row, so a `DECRC`
    /// there drew the next character on that row, over its first column
    /// on the last row, where xterm wraps and scrolls (see
    /// [`save_pending_at`](Self::save_pending_at)). It is saved pending at
    /// the width there is now, since xterm's save keeps its wrap flag
    /// whatever the width since: saved at the column it was made at, past
    /// the last of the width then, it was left mid-row with no wrap on a
    /// wider screen. Each slot left holding a save pending wrap is noted in
    /// `pending_saves`, for a resize to keep it so.
    ///
    /// The save is made with the origin mode that screen saved last, which
    /// the tracker keeps across the switch, as xterm keeps `sc[1]` (#819).
    /// Made with origin mode off, a `DECRC` there under origin mode turned
    /// it off, and the region set next homed the cursor to row 0, not to
    /// the region's top.
    fn enter_1049(&mut self, from: usize, save: SavedCursor) {
        // vt100's save went to the main screen's slot when the list was
        // written there and names no `47` before `1049`, whose switch sends
        // it to the alternate grid, cleared since. It holds the cursor
        // homed when the list names `6` before `1049`.
        if from == 0 && !self.tracker.names_47_before_1049() {
            let pending = save.pending && !self.tracker.names_6_before_1049();
            self.pending_saves[0] = pending.then_some(save.at.0);
        }
        self.saved[from] = Some(save);
        // The alternate grid's slot, cleared, is made again below.
        self.pending_saves[1] = None;
        let Some((row, col, pending)) = self.saved[1]
            .as_ref()
            .map(|saved| (saved.at.0, saved.at.1, saved.pending))
        else {
            return;
        };
        let screen = self.parser.screen();
        let (rows, cols) = size(screen);
        let (here_row, here_col) = screen.cursor_position();
        let origin = self.tracker.origin_mode();
        let saved_origin = self.tracker.saved_origin();
        if saved_origin != origin {
            self.feed(decom(saved_origin));
        }
        let row = row.min(rows - 1);
        if pending {
            self.save_pending_at(row);
            self.pending_saves[1] = Some(row);
        } else {
            self.move_to(row, col.min(cols - 1));
            self.feed(b"\x1b7");
        }
        if saved_origin != origin {
            self.feed(decom(origin));
        }
        self.place_cursor(here_row, here_col);
    }

    /// Whether a colour is in force on the grid: what xterm fills a row or
    /// cell a scroll or an insert brings in with (`TERM_COLOR_FLAGS` and
    /// the colour pair, screen.c 1096 and 863), and vt100 does not (#818).
    fn colours_in_force(&self) -> bool {
        let screen = self.parser.screen();
        screen.fgcolor() != ::vt100::Color::Default || screen.bgcolor() != ::vt100::Color::Default
    }

    /// Whether a line feed now scrolls a row in that must be filled: the
    /// cursor is on the bottom margin, inside the region, where vt100's
    /// `row_inc_scroll` scrolls, and a colour is in force.
    fn scrolls_at_line_feed(&self) -> bool {
        let row = self.parser.screen().cursor_position().0;
        self.colours_in_force()
            && row == self.tracker.bottom_margin()
            && self.tracker.in_scroll_region(row)
    }

    /// Fill rows `first` to `last` of the grid on display, inclusive, with
    /// the colours in force, as xterm's `ScrnClearLines` fills the rows a
    /// scroll, `IL` or `DL` brings in (#818). `VPA` moves the cursor to
    /// each and back, since vt100 reads it as an absolute row whatever
    /// origin mode says, and keeps the column, a pending wrap included.
    fn fill_rows(&mut self, first: u16, last: u16) {
        if !self.colours_in_force() || first > last {
            return;
        }
        let row = self.parser.screen().cursor_position().0;
        if (first, last) == (row, row) {
            // A line feed's row, the common case, needs no move.
            self.in_colours("\x1b[2K");
            return;
        }
        let mut ops = String::new();
        for fill in first..=last {
            ops.push_str(&format!("\x1b[{}d\x1b[2K", fill + 1));
        }
        ops.push_str(&format!("\x1b[{}d", row + 1));
        self.in_colours(&ops);
    }

    /// Carry out the `DL` whose final byte the tracker has just read, with
    /// everything before that byte fed.
    ///
    /// xterm's `DeleteLine` (util.c) saves the lines it deletes from the
    /// top of the main screen, wherever the scroll region ends, as it saves
    /// the ones that scroll off. vt100 saves none for `DL`. It does for
    /// `SU`, which leaves the same screen when the cursor is on row 0 and
    /// the region starts there, so that is what it is given then (#952).
    fn delete_lines(&mut self) {
        let screen = self.parser.screen();
        let at_top = screen.cursor_position().0 == 0
            && !screen.alternate_screen()
            && self.tracker.in_scroll_region(0);
        match self.tracker.shift_written(b'M') {
            Some(count) if at_top => {
                self.feed(CSI_IGNORED);
                self.feed(format!("\x1b[{count}S").as_bytes());
            }
            _ => self.feed(b"M"),
        }
    }

    /// Fill what the `IL`, `DL`, `SU` or `SD` that just ended on `b`
    /// brought in, with the colours in force, as xterm does (#818): vt100
    /// brings in default rows. Computed as vt100 carried it out, from the
    /// cursor after it, which none of them moves but `IL` and `DL`'s
    /// carriage return.
    fn fill_shifted(&mut self, b: u8) {
        let Some(count) = self.tracker.shift_written(b) else {
            return;
        };
        if !self.colours_in_force() {
            return;
        }
        let row = self.parser.screen().cursor_position().0;
        let (top, bottom) = (self.tracker.top_margin(), self.tracker.bottom_margin());
        let region = bottom - top + 1;
        match b {
            b'L' | b'M' if self.tracker.in_scroll_region(row) => {
                let moved = count.min(bottom - row + 1);
                if b == b'L' {
                    self.fill_rows(row, row + moved - 1);
                } else {
                    self.fill_rows(bottom + 1 - moved, bottom);
                }
            }
            b'S' => self.fill_rows(bottom + 1 - count.min(region), bottom),
            b'T' => self.fill_rows(top, top + count.min(region) - 1),
            _ => {}
        }
    }

    /// Fill what a [`Motion`] just carried out brought in, with the colours
    /// in force, as xterm does (#818): the cells `ICH` and `DCH` shift in,
    /// which [`carry_out`](Self::carry_out) leaves the cursor on the
    /// column of, and the row a line feed or `RI` scrolls in. `row` is the
    /// cursor's row before the motion, and `scrolls` whether a line feed
    /// scrolled from there.
    fn fill_motion(&mut self, motion: Motion, row: u16, scrolls: bool) {
        if !self.colours_in_force() {
            return;
        }
        let (_, col) = self.parser.screen().cursor_position();
        let (_, cols) = size(self.parser.screen());
        match motion {
            // `Row::insert` and `Row::remove` move the cells from the
            // cursor's column on, which `carry_out` has put on the grid.
            Motion::InsertChars(n) if col < cols => {
                self.in_colours(&format!("\x1b[{}X", n.min(cols - col)));
            }
            Motion::DeleteChars(n) if col < cols => {
                let width = n.min(cols - col);
                self.in_colours(&format!(
                    "\x1b[{}G\x1b[{width}X\x1b[{}G",
                    cols - width + 1,
                    col + 1
                ));
            }
            Motion::LineFeed if scrolls => {
                let bottom = self.tracker.bottom_margin();
                self.fill_rows(bottom, bottom);
            }
            // At the top margin `RI` scrolls the region down; above it
            // `carry_out` moves the cursor alone, and below it nothing
            // scrolls.
            Motion::ReverseIndex if row == self.tracker.top_margin() => {
                self.fill_rows(row, row);
            }
            _ => {}
        }
    }
}

/// The final byte a CSI vt100 would carry out by misreading it reaches it
/// with: one it has no `SP` and no `?` form of, so that it hands the
/// sequence to its callback, and the record, told the real final, lists
/// it. That is a DECSCUSR with a sub-parameter, which vt100 carries out by
/// its first value and xterm does not (#804), and a private mode or erase
/// with an intermediate, which it takes for the form without (#958).
const MISREAD_STAND_IN: &[u8] = b"p";

/// What ends a `REP` in place of its final byte, so that no parser carries
/// it out: an intermediate, then a parameter byte, which vte takes for a
/// malformed sequence and ignores up to the final byte (`CsiIntermediate`
/// to `CsiIgnore`), with no dispatch and so no callback. The sequence's own
/// bytes before it still go to both parsers, so its ESC still ends a string
/// it ended, and the rewriters hold and release it as ever.
const REP_IGNORED: &[u8] = b" 0b";

/// What ends `IND` or `NEL` (`ESC D`, `ESC E`) in place of its final byte,
/// whose ESC is fed already: a CSI vte ignores as it ignores
/// [`REP_IGNORED`], so vt100, which would list the escape, never sees it
/// (#816).
const ESC_IGNORED: &[u8] = b"[ 0b";

/// U+FE0F as the bytes it arrives in. Its first byte is a UTF-8 lead byte,
/// never a continuation or an ASCII byte, so matching it at a character
/// boundary is enough, and no character-set glyph is ever staged from it.
const VS16_BYTES: &[u8] = "\u{fe0f}".as_bytes();

/// The character `text` starts with, as the bytes it takes and the columns
/// the grid gives it: none for one that joins the cell before it, or that
/// the grid does not draw at all, a C1 control. The emulator is handed whole
/// characters; a byte that is not one takes no column here.
fn leading_char(text: &[u8]) -> (usize, usize) {
    if text[0].is_ascii() {
        return (1, 1);
    }
    text[..text.len().min(4)]
        .utf8_chunks()
        .next()
        .and_then(|chunk| chunk.valid().chars().next())
        .map_or((1, 0), |c| {
            (c.len_utf8(), crate::width::char_columns(c).unwrap_or(0))
        })
}

/// Whether an emoji-presentation selector joining a cell that holds
/// `contents` makes it two columns wide: vt100's own test, on the contents
/// it would hold (an empty cell gains a space first). A cell already
/// holding 18 bytes takes no more characters at all, so nothing widens it.
fn widens(contents: &str) -> bool {
    use unicode_width::UnicodeWidthStr as _;
    let base = if contents.is_empty() { " " } else { contents };
    contents.len() < 18 && format!("{base}{}", crate::width::VS16).width() > 1
}

/// The SGR that sets the primary parser's attributes to the colours `fg`
/// and `bg` alone, from a reset, as vt100 reads them back.
fn colours_sgr(fg: ::vt100::Color, bg: ::vt100::Color) -> String {
    let mut sgr = String::from("\x1b[0");
    for (color, base) in [(fg, 38), (bg, 48)] {
        match color {
            ::vt100::Color::Default => {}
            ::vt100::Color::Idx(i) => sgr.push_str(&format!(";{base};5;{i}")),
            ::vt100::Color::Rgb(r, g, b) => sgr.push_str(&format!(";{base};2;{r};{g};{b}")),
        }
    }
    sgr.push('m');
    sgr
}

/// The SGR that sets `cell`'s attributes on the primary parser, from a
/// reset: vt100's own reading of each, so the cell drawn with it is the
/// cell it was.
fn primary_sgr(cell: &::vt100::Cell) -> String {
    let mut sgr = String::from("\x1b[0");
    let color = |sgr: &mut String, color: ::vt100::Color, base: u8| match color {
        ::vt100::Color::Default => {}
        ::vt100::Color::Idx(i) => sgr.push_str(&format!(";{base};5;{i}")),
        ::vt100::Color::Rgb(r, g, b) => sgr.push_str(&format!(";{base};2;{r};{g};{b}")),
    };
    color(&mut sgr, cell.fgcolor(), 38);
    color(&mut sgr, cell.bgcolor(), 48);
    for (on, param) in [
        (cell.bold(), ";1"),
        (cell.dim(), ";2"),
        (cell.italic(), ";3"),
        (cell.underline(), ";4"),
        (cell.inverse(), ";7"),
    ] {
        if on {
            sgr.push_str(param);
        }
    }
    sgr.push('m');
    sgr
}

/// The `DECOM` that sets origin mode to `on`. vt100 homes the cursor for
/// either.
fn decom(on: bool) -> &'static [u8] {
    if on {
        b"\x1b[?6h"
    } else {
        b"\x1b[?6l"
    }
}

/// The last character of `row`, when the row's last column holds one: its
/// column, the one before the last for a wide character's second half, and
/// its cell. `None` for a blank last column.
fn last_drawn(screen: &::vt100::Screen, row: u16) -> Option<(u16, &::vt100::Cell)> {
    let (_, cols) = size(screen);
    let last = cols - 1;
    let col = if last > 0
        && screen
            .cell(row, last)
            .is_some_and(::vt100::Cell::is_wide_continuation)
    {
        last - 1
    } else {
        last
    };
    screen
        .cell(row, col)
        .filter(|cell| cell.has_contents())
        .map(|cell| (col, cell))
}

/// The first half of the wide character an insert of `n` columns at
/// column `at` of `row` pushes across the right margin, when one is: the
/// character whose second half is the first column pushed out. xterm's
/// `InsertChar` finds it with `DamagedCells` at `max_col - amount + 1` and
/// clears both halves before it shifts the row (util.c 1935-1952), so the
/// half that stays is a blank in the colours in force; vt100's
/// `Row::insert` leaves it a blank in the character's own attributes. One
/// whose first half is left of `at` is the character the cursor splits,
/// which the insert repairs as its own (#822).
fn pushed_past_margin(screen: &::vt100::Screen, row: u16, at: u16, n: u16) -> Option<u16> {
    let (_, cols) = size(screen);
    let out = cols - n.min(cols.saturating_sub(at));
    (out > at
        && screen
            .cell(row, out)
            .is_some_and(::vt100::Cell::is_wide_continuation))
    .then(|| out - 1)
}

/// The first halves of the wide characters an erase splits: the one whose
/// second half is the first cell it clears of the cursor's row, and the one
/// whose first half is the last. The erase is the `ECH`, `EL` or `ED` that
/// ends on `b` with the parameter `ps`, from the cursor at `(row, col)`,
/// which starts from the last column when a wrap is pending. xterm's
/// `ClearRight` and `ClearLeft` find both with `DamagedCurCells` and clear
/// the halves the erase does not reach (util.c 2271-2342); vt100's
/// `Row::erase` blanks them in the attributes they had (#930). An erase of
/// whole rows splits nothing.
fn split_by_erase(
    screen: &::vt100::Screen,
    row: u16,
    col: u16,
    b: u8,
    ps: u16,
) -> [Option<u16>; 2] {
    let (_, cols) = size(screen);
    let at = col.min(cols - 1);
    let (first, last) = match (b, ps) {
        (b'X', count) => (at, at + count.clamp(1, cols - at) - 1),
        (_, 0) => (at, cols - 1),
        (_, 1) => (0, at),
        _ => return [None; 2],
    };
    let second_half = |col| {
        screen
            .cell(row, col)
            .is_some_and(::vt100::Cell::is_wide_continuation)
    };
    [
        first.checked_sub(1).filter(|_| second_half(first)),
        second_half(last + 1).then_some(last),
    ]
}

/// What ends a CSI the emulator carries out itself in place of its final
/// byte: [`REP_IGNORED`], which vte ignores, so neither parser acts on the
/// sequence and the record lists nothing.
const CSI_IGNORED: &[u8] = REP_IGNORED;

impl Vt100Emulator {
    /// Carry out a [`Motion`] whose bytes before the final one are fed:
    /// `last` is that final byte, fed as it is when vt100 does what xterm
    /// does from this cursor, and replaced by [`CSI_IGNORED`] and moves
    /// vt100 gets right when it does not. Both parsers are fed either way,
    /// so the shadow keeps the same shape.
    fn carry_out(&mut self, motion: Motion, last: &[u8]) {
        let screen = self.parser.screen();
        let (rows, cols) = size(screen);
        let (row, col) = screen.cursor_position();
        // xterm keeps a cursor pending wrap on the last column, and each of
        // these starts from that column and resets the wrap: `CursorUp`,
        // `CursorDown`, `CursorSet` and `CursorBack` (cursor.c), and
        // `InsertChar` and `DeleteChar` (util.c), all end in `ResetWrap`,
        // as does `xtermIndex`, the line feed, through `CursorDown`. vt100
        // keeps the cursor a column past the last instead, where these
        // left a wrap pending or counted from (#814).
        let pending = col >= cols;
        let at = col.min(cols - 1);
        let (top, bottom) = (self.tracker.top_margin(), self.tracker.bottom_margin());
        let origin = self.tracker.origin_mode();
        // The row xterm's vertical motion leaves the cursor on, when
        // vt100's would differ: `CUU` and `CPL` from below the region stop
        // at its top margin, and `CUD` and `CNL` from above it at its
        // bottom margin, where vt100 goes on to the screen's edge (#821),
        // under origin mode VPA counts from the top margin where vt100
        // counts from row 0 (#821), and at a pending wrap vt100 keeps the
        // wrap. Inside the region, outside origin mode and with no wrap
        // pending, vt100 already does what xterm does.
        let vertical = match motion {
            Motion::Up(n) | Motion::PrevLine(n) if row > bottom || pending => {
                let min = if row < top { 0 } else { top };
                Some(row.saturating_sub(n).max(min))
            }
            Motion::Down(n) | Motion::NextLine(n) if row < top || pending => {
                let max = if row > bottom { rows - 1 } else { bottom };
                Some(row.saturating_add(n).min(max))
            }
            Motion::Row(n) if origin => Some((n - 1).saturating_add(top).min(bottom)),
            Motion::Row(n) if pending => Some((n - 1).min(rows - 1)),
            _ => None,
        };
        if let Some(to) = vertical {
            let col = match motion {
                Motion::NextLine(_) | Motion::PrevLine(_) => 0,
                _ => at,
            };
            self.feed(CSI_IGNORED);
            self.move_to(to, col);
            return;
        }
        match motion {
            Motion::InsertChars(n) => {
                // xterm's `InsertChar` (util.c 1887) repairs a wide
                // character the cursor splits before it shifts the row:
                // `DamagedCurCells` finds it and `RepairInsertChar` clears
                // it with `ClearInLine2`. vt100's `Row::insert` moves the
                // continuation flag onto the inserted blank instead, and
                // the character stayed whole on the far side of it (#822).
                // So the character is erased first, by `ECH` from its first
                // half in the colours in force, and the `ICH` follows,
                // from the last column at a pending wrap (#814).
                //
                // xterm then repairs a character the insert pushes across
                // the right margin the same way, which vt100's
                // `Row::insert` left half there, a blank in the
                // character's own attributes — see [`pushed_past_margin`].
                let splits = at > 0
                    && screen
                        .cell(row, at)
                        .is_some_and(::vt100::Cell::is_wide_continuation);
                let pushed = pushed_past_margin(screen, row, at, n);
                if splits || pending || pushed.is_some() {
                    self.feed(CSI_IGNORED);
                    if splits {
                        self.feed(format!("\x1b[{at}G\x1b[2X").as_bytes());
                        // In the colours alone, as `ClearInLine2` clears
                        // through `ClearCells` (#817).
                        self.erase_in_colours("\x1b[2X");
                    }
                    if let Some(first) = pushed {
                        self.erase_wide(first);
                    }
                    self.feed(format!("\x1b[{}G\x1b[{n}@", at + 1).as_bytes());
                } else {
                    self.feed(last);
                }
            }
            Motion::DeleteChars(n) => {
                // xterm's `DeleteChar` (util.c 1987) clears what the delete
                // leaves of a wide character before it shifts the row:
                // `DamagedCurCells` finds the first half of one the cursor
                // is on the second half of, and the second half of one the
                // range ends on the first half of (util.c 190-211), and
                // `ClearInLine` blanks them (util.c 2036-2042), in the
                // colours in force, as every erase is. vt100's
                // `Row::remove` blanks them with `clear_wide`, which keeps
                // each half's own attributes, the character's on the first
                // and the default on the second (#891). So they are erased
                // first, as for `ICH` (#822), and the `DCH` follows, which
                // deletes the rest, from the last column at a pending wrap
                // (#814).
                let wide_continuation = |col| {
                    screen
                        .cell(row, col)
                        .is_some_and(::vt100::Cell::is_wide_continuation)
                };
                let splits = at > 0 && wide_continuation(at);
                // The column after the range, where the second half of a
                // character the range ends on the first half of stands. A
                // range that runs to the last column has none.
                let end = at + n.min(cols - at);
                let leaves = wide_continuation(end);
                if splits || leaves || pending {
                    self.feed(CSI_IGNORED);
                    if splits {
                        self.feed(format!("\x1b[{at}G\x1b[2X").as_bytes());
                        self.erase_in_colours("\x1b[2X");
                    }
                    if leaves {
                        self.feed(format!("\x1b[{}G\x1b[X", end + 1).as_bytes());
                        self.erase_in_colours("\x1b[X");
                    }
                    self.feed(format!("\x1b[{}G\x1b[{n}P", at + 1).as_bytes());
                } else {
                    self.feed(last);
                }
            }
            // xterm's `CursorBack` goes left from the last column, without
            // reverse wrap, which termlens does not model.
            Motion::Back(n) if pending => {
                self.feed(CSI_IGNORED);
                self.move_to(row, at.saturating_sub(n));
            }
            // Above the region xterm's `RI` is `CursorUp`, which stops at
            // row 0; vt100 scrolled the region down from there. The escape
            // is taken from vt100 as `IND`'s is.
            Motion::ReverseIndex if row < top => {
                self.feed(ESC_IGNORED);
                self.move_to(row.saturating_sub(1), at);
            }
            // A line feed and a backspace go on as vt100 has them, from
            // the last column: before them, since they are no sequence a
            // move could cut. Both leave no wrap pending.
            Motion::LineFeed | Motion::Backspace => {
                if pending {
                    self.feed(format!("\x1b[{cols}G").as_bytes());
                }
                self.feed(last);
                self.wrap_settled = true;
            }
            // An ignored region is ignored whole, the cursor and a pending
            // wrap included. A region set homes the cursor to row 0
            // outside origin mode; vt100 homes it to the top margin, where
            // origin mode puts it.
            Motion::Margins { valid: false } => self.feed(CSI_IGNORED),
            Motion::Margins { valid: true } => {
                self.feed(last);
                if !origin {
                    self.feed(b"\x1b[H");
                }
            }
            // `RI` from the region or below it, where vt100 moves and
            // scrolls as xterm does, but keeps a pending wrap.
            Motion::ReverseIndex => {
                self.feed(last);
                if pending {
                    self.feed(format!("\x1b[{cols}G").as_bytes());
                }
            }
            Motion::Up(_)
            | Motion::Down(_)
            | Motion::NextLine(_)
            | Motion::PrevLine(_)
            | Motion::Row(_)
            | Motion::Back(_) => self.feed(last),
        }
    }

    /// Put a cursor pending wrap back on the last column, which is how
    /// vt100 cancels a wrap, before a line feed `IND` hands it: xterm's
    /// `xtermIndex` resets the wrap through `CursorDown` (#814).
    fn cancel_pending_wrap(&mut self) {
        let screen = self.parser.screen();
        let (_, cols) = size(screen);
        if screen.cursor_position().1 >= cols {
            self.feed(format!("\x1b[{cols}G").as_bytes());
        }
    }

    /// Move the cursor to `row`, `col` of the screen, whatever the margins
    /// and origin mode: vt100's `VPA` and `CHA` count from the top-left
    /// corner in every mode.
    fn move_to(&mut self, row: u16, col: u16) {
        self.feed(format!("\x1b[{}d\x1b[{}G", row + 1, col + 1).as_bytes());
    }

    /// [`move_to`](Self::move_to), or for the column past the last, where
    /// vt100 keeps a cursor pending wrap, the last column drawn again, or a
    /// blank one stood in for (#753) — see
    /// [`redraw_last_column`](Self::redraw_last_column).
    fn place_cursor(&mut self, row: u16, col: u16) {
        let (_, cols) = size(self.parser.screen());
        if col < cols {
            self.move_to(row, col);
        } else {
            self.feed(format!("\x1b[{}d", row + 1).as_bytes());
            self.redraw_last_column(row);
        }
    }

    /// Carry the cursor, the margins and origin mode across a switch of
    /// screens, which vt100 keeps per grid and xterm per terminal:
    /// `SwitchBufs` (charproc.c 9564) swaps the line buffers and moves
    /// neither the cursor nor `top_marg` and `bot_marg`, and origin mode is
    /// one of the terminal's flags (#820). vt100 put the cursor where the
    /// other grid last had it, and `?1049h` cleared the alternate grid's
    /// cursor, region and mode, so `ab` CR LF `abc` `CSI ? 1049 h` `X` drew
    /// the `X` at the top-left.
    ///
    /// `before` is the cursor and the screen on display before the switch's
    /// final byte. The margins and the mode are the tracker's, which has
    /// carried them already. The cursor is the one before the switch, but
    /// for `1049`: its set clears the screen, which resets a pending wrap
    /// (`ClearScreen`, util.c 2356), and its reset restores the cursor
    /// saved on the main screen, as vt100 has done (charproc.c 7732). A
    /// list that also names `6` homes the cursor on one side of the switch
    /// or the other; it is carried from before the list, as if it named the
    /// switch alone.
    ///
    /// The restore is xterm's `CursorRestore`, which puts the cursor back
    /// through `CursorSet`: under origin mode that keeps it above the
    /// bottom margin, which the region carried across may have moved up
    /// since the save (cursor.c 484-494 and 86-91, #892). And it puts a
    /// pending wrap back after, which vt100's restore left pending and its
    /// save still holds, so `DECRC` puts it back again, whatever the last
    /// column holds, and `VPA` keeps it on the way to the margin. Drawing
    /// the last column again found nothing to draw on a blank one and left
    /// the cursor at the start of the next row, below the region.
    fn carry_across_switch(&mut self, before: ((u16, u16), bool), leaving: bool) {
        let ((row, col), was_alternate) = before;
        let screen = self.parser.screen();
        let switched = screen.alternate_screen() != was_alternate;
        let named_1049 = self.tracker.named_1049();
        if !switched && !named_1049 {
            return;
        }
        let (_, cols) = size(screen);
        let (row, col) = match (named_1049, leaving) {
            (true, true) => screen.cursor_position(),
            (true, false) => (row, col.min(cols - 1)),
            (false, _) => (row, col),
        };
        let (top, bottom) = (self.tracker.top_margin(), self.tracker.bottom_margin());
        let origin = self.tracker.origin_mode();
        // Both home the cursor in vt100, which is put back after them.
        self.feed(format!("\x1b[{};{}r", top + 1, bottom + 1).as_bytes());
        self.feed(decom(origin));
        let restored = named_1049 && leaving;
        let to = if restored && origin {
            row.min(bottom)
        } else {
            row
        };
        if restored && col >= cols {
            self.feed(format!("\x1b8\x1b[{}d", to + 1).as_bytes());
        } else {
            self.place_cursor(to, col);
        }
    }
}

impl Emulator for Vt100Emulator {
    fn process(&mut self, bytes: &[u8]) -> Processed {
        // How much of this segment the grid has already been given. A
        // graphics payload moves it mid-segment, and so does a byte the
        // invoked character set redefines: that byte is staged as the glyph
        // it draws instead of being sliced through, and everything else is
        // fed in one go, exactly as before.
        let mut fed = 0;
        // Where the bytes a reservation or a selector already accounted for
        // end, so each character is looked at once.
        let mut run_until = 0;
        // Whether a sequence may have changed the colours since the grid
        // was last read for a line feed: what decides whether the next line
        // feed must split the feed to read them (#818). A stream with no
        // colour in force and no escape since never splits; one the last
        // read left inside a sequence may end it with no ESC in this one.
        let mut unsettled = self.tracker.mid_sequence();
        // Nothing outside a read is tracked, so a read starts unsettled.
        self.wrap_settled = false;
        for (i, &byte) in bytes.iter().enumerate() {
            if byte == 0x1b {
                unsettled = true;
            }
            // A resize inside a sequence ended origin mode in the tracker
            // and owes it to vt100, where the sequence has ended (#826).
            if self.origin_owed != [false; 2] && !self.tracker.mid_sequence() {
                self.feed_staged(&bytes[fed..i]);
                fed = i;
                self.end_origin_mode();
            }
            // A line feed at the bottom margin scrolls a row in, which xterm
            // fills with the colours in force and vt100 leaves default
            // (#818). Whether it scrolls is the cursor's, so what came
            // before it is fed first; when it does, it is fed too and the
            // row filled. VT and FF are line feeds to both. One inside an
            // escape is left alone: the parsers are in the sequence there.
            // The grid's colours are as of the last feed, so with no escape
            // since and none in force, there is nothing to read.
            //
            // A line feed with a wrap possibly pending is the `Motion` arm's,
            // which carries it out and fills from there; this one handles
            // the line feed that arm leaves to the bulk feed (#814). The
            // feed here leaves the wrap as it was, since what it fed was
            // read for it already.
            if matches!(byte, b'\n' | 0x0b | 0x0c)
                && !self.tracker.mid_sequence()
                && (unsettled || self.colours_in_force())
            {
                let settled = self.wrap_settled;
                self.feed_staged(&bytes[fed..i]);
                self.wrap_settled = settled;
                fed = i;
                unsettled = false;
                if settled && self.scrolls_at_line_feed() {
                    self.feed(&bytes[i..=i]);
                    self.wrap_settled = true;
                    fed = i + 1;
                    let bottom = self.tracker.bottom_margin();
                    self.fill_rows(bottom, bottom);
                }
            }
            // A character is handled at the live cursor, with everything
            // owed to the grid fed first, wherever it falls in the read:
            // the screen must not depend on where the PTY split the output
            // (#624). Two kinds need it. The emoji-presentation selector can
            // widen the cell before it, which vt100 lays out wrong at the
            // bottom margin (#619) and which insert mode must make room for.
            // And in insert mode every character pushes the rest of its row
            // right — see `reserve_insert`.
            //
            // A third kind is the character drawn after something that may
            // have put the cursor on a wide character's second half, which
            // erases the character it splits first — see
            // `erase_split_wide`. Text drawn in a run never lands on one.
            // One that takes no column draws nothing there: it is let
            // through alone, and the next one is asked about (#911).
            if i >= run_until && !self.tracker.mid_sequence() && is_printable(byte) {
                if bytes[i..].starts_with(VS16_BYTES) {
                    self.feed_staged(&bytes[fed..i]);
                    self.draw_selector();
                    fed = i + VS16_BYTES.len();
                    run_until = fed;
                } else {
                    let mut drawn = true;
                    if self.tracker.split_check_due() {
                        let (len, width) = leading_char(&bytes[i..]);
                        drawn = width > 0;
                        if drawn {
                            self.tracker.settle_split_check();
                            self.feed_staged(&bytes[fed..i]);
                            fed = i;
                            self.erase_split_wide(width);
                        } else {
                            run_until = i + len;
                        }
                    }
                    if drawn && self.tracker.insert_mode() {
                        self.feed_staged(&bytes[fed..i]);
                        fed = i;
                        run_until = i + self.reserve_insert(&bytes[i..]);
                    }
                }
            }
            // What a byte does to the sequence it is in, for the few that
            // may do something to one.
            let (misread, omitted) = if self.tracker.asks_before(byte) {
                self.before_step(bytes, i, &mut fed)
            } else {
                (None, None)
            };
            // Asked before the step, because whether this byte is a character
            // at all depends on the state the tracker is in before it — and
            // a designation's own final byte must not be drawn.
            if let Some(glyph) = self.tracker.charset_glyph(byte) {
                self.staged.extend_from_slice(&bytes[fed..i]);
                self.staged.extend_from_slice(glyph.as_bytes());
                fed = i + 1;
            }
            let stop = match self.tracker.step(byte) {
                SeqEvent::SyncEnd => Some(Stop::FrameComplete(self.close_frame())),
                SeqEvent::Query(query) => Some(Stop::Query(query)),
                SeqEvent::Graphics(payload, placement) => {
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    self.place_graphics(*payload, &placement);
                    None
                }
                // The upload a query completed is placed before the query
                // is answered, as kitty places it before it replies (#672).
                SeqEvent::GraphicsQuery(payload, placement, query) => {
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    self.place_graphics(*payload, &placement);
                    Some(Stop::Query(query))
                }
                SeqEvent::SoftReset => {
                    // The tracker has reset what it holds; the grid's
                    // modes are vt100's, which does not implement DECSTR,
                    // so it is handed the sequences that reset them one by
                    // one. The soft reset itself goes through first, in
                    // stream order, then the replay.
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    let pending = self.soft_reset();
                    // The replay ends in a save, into the slot of the screen
                    // on display, as xterm's soft reset saves (charproc.c
                    // 14559): the defaults, at the top-left (#819), with
                    // the wrap flag, which xterm's save keeps. A save made
                    // pending wrap is kept at the end of the top row, as
                    // `soft_reset` made it, for `CSI ? 1049 h` to make
                    // again on the alternate screen.
                    let screen = self.parser.screen();
                    let (_, cols) = size(screen);
                    let grid = usize::from(screen.alternate_screen());
                    self.saved[grid] = Some(SavedCursor {
                        at: (0, if pending { cols } else { 0 }),
                        pending,
                        ..self.cursor_save()
                    });
                    None
                }
                SeqEvent::HardReset => {
                    // The tracker closed any open update; the frame it
                    // began is dropped with it (#623).
                    self.frame_started = None;
                    self.feed_history_reset(&bytes[fed..i], &bytes[i..=i], true);
                    fed = i + 1;
                    self.saved = [None, None];
                    self.lent = [None, None];
                    self.pending_saves = [None, None];
                    None
                }
                SeqEvent::ScrollbackErased => {
                    self.feed_history_reset(&bytes[fed..i], &bytes[i..=i], false);
                    fed = i + 1;
                    None
                }
                SeqEvent::AlternateScreen { leaving, sync } => {
                    // On the way in, everything before the final byte goes
                    // first, so the capture that feed runs reads the main
                    // screen's history while it is still the one on display
                    // (#622).
                    //
                    // On the way out the final byte's own feed is the
                    // capture that reads the main screen back, before the
                    // rest of the read scrolls it. A taller resize while it was
                    // hidden pulled rows back out of its history; settled in
                    // one feed with new rows scrolling off, the rows pulled
                    // back and the rows pushed cancelled in the length, and
                    // the copy kept a row the grid had taken back and lost
                    // the row that scrolled, by where the read split (#682).
                    //
                    // The final byte is fed alone both ways, so the cursor
                    // and the margins can be carried across the switch as
                    // xterm keeps them (#820): read before it, and set on
                    // the new screen after it.
                    //
                    // A list naming 2026 too opens or closes an update as
                    // well, once the switch is carried out: a frame event
                    // returned in place of this one had left the switch
                    // half done, the grid's region its own.
                    self.feed_staged(&bytes[fed..i]);
                    let screen = self.parser.screen();
                    let before = (screen.cursor_position(), screen.alternate_screen());
                    let save = self.cursor_save();
                    self.feed_staged(&bytes[i..=i]);
                    fed = i + 1;
                    self.settle_lent_saves(before.1, leaving);
                    self.carry_across_switch(before, leaving);
                    // `1049` saves the cursor on the way in, into the slot
                    // of the screen it leaves, and restores the main
                    // screen's on the way out (charproc.c 7732-7741), in
                    // the slots kept here (#819).
                    if self.tracker.named_1049() {
                        if leaving {
                            self.restore_rendition();
                        } else {
                            self.enter_1049(usize::from(before.1), save);
                        }
                    }
                    match sync {
                        Some(SyncEdge::Begin) => {
                            self.begin_frame();
                            Some(Stop::UpdateBegun)
                        }
                        Some(SyncEdge::End) => Some(Stop::FrameComplete(self.close_frame())),
                        None => None,
                    }
                }
                SeqEvent::CursorSaved => {
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    let screen = usize::from(self.parser.screen().alternate_screen());
                    let save = self.cursor_save();
                    self.pending_saves[screen] = save.pending.then_some(save.at.0);
                    self.saved[screen] = Some(save);
                    // Saved over the slot: no save is owed for it.
                    self.lent[screen] = None;
                    None
                }
                SeqEvent::CursorRestored => {
                    // A slot lent to a pending wrap holds a stand-in, so the
                    // save it owes goes back first, which leaves the cursor
                    // where `DECRC` from that save would, and vt100 is
                    // handed an escape it ignores in place of this one, as
                    // `IND` is.
                    self.feed_staged(&bytes[fed..i]);
                    fed = i + 1;
                    let screen = usize::from(self.parser.screen().alternate_screen());
                    if self.lent[screen].is_some() {
                        self.feed(ESC_IGNORED);
                        self.repay_lent_save();
                    } else {
                        self.feed(&bytes[i..=i]);
                    }
                    self.keep_restored_cursor_in_region();
                    self.restore_rendition();
                    None
                }
                SeqEvent::Tabs(op) => {
                    self.apply_tabs(op, &bytes[fed..i], &bytes[i..=i]);
                    fed = i + 1;
                    None
                }
                SeqEvent::LinesMoved => {
                    // xterm's `InsertLine` and `DeleteLine` move the cursor
                    // to the left margin and reset a pending wrap, inside
                    // the region only; vt100 moves the lines alone (#686).
                    // A CR does both in vt100, and in the shadow with it.
                    // The row is read after the sequence, which never
                    // moves it.
                    if byte == b'M' {
                        self.feed_staged(&bytes[fed..i]);
                        self.delete_lines();
                    } else {
                        self.feed_staged(&bytes[fed..=i]);
                    }
                    fed = i + 1;
                    let row = self.parser.screen().cursor_position().0;
                    if self.tracker.in_scroll_region(row) {
                        self.feed(b"\r");
                    }
                    self.fill_shifted(byte);
                    None
                }
                SeqEvent::Shifted => {
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    self.fill_shifted(byte);
                    None
                }
                SeqEvent::Erased => {
                    // xterm keeps a cursor pending wrap on the last column,
                    // erases from that column and resets the wrap
                    // (`ClearRight`, `ClearInLine2` and `ClearScreen` in
                    // util.c). vt100 keeps it one column past the last, so
                    // an erase that starts at the cursor cleared nothing of
                    // its row, and every erase left the wrap pending:
                    // `abcde` `CSI K` `X` put the X on the next row, where
                    // xterm draws it over the e (#809). The wrap is read
                    // before the final byte, which vt100 carries the erase
                    // out on. Then the cursor goes back onto the last
                    // column, which is how vt100 cancels a wrap, and the
                    // cell there is erased as the erase would have erased
                    // it, in the attributes in force. An erase that reached
                    // the cell already leaves nothing to change. Both
                    // parsers are fed, so the shadow keeps the same shape.
                    //
                    // The wide characters it splits are read before it too,
                    // and erased whole after it.
                    self.feed_staged(&bytes[fed..i]);
                    let erase = self.tracker.erase_written(byte);
                    let screen = self.parser.screen();
                    let (row, col) = screen.cursor_position();
                    let (_, cols) = size(screen);
                    let split = match erase {
                        Some(ps) if self.tracker.wide_printed() => {
                            split_by_erase(screen, row, col, byte, ps)
                        }
                        _ => [None; 2],
                    };
                    self.feed_staged(&bytes[i..=i]);
                    fed = i + 1;
                    if col >= cols {
                        self.feed(format!("\x1b[{cols}G\x1b[X").as_bytes());
                    }
                    if let Some(ps) = erase {
                        self.erase_in_colours(&format!("\x1b[{ps}{}", char::from(byte)));
                    }
                    if split != [None; 2] {
                        for first in split.into_iter().flatten() {
                            self.erase_wide(first);
                        }
                        self.feed(format!("\x1b[{}G", col.min(cols - 1) + 1).as_bytes());
                    }
                    None
                }
                SeqEvent::Repeat { glyph, count } => {
                    // vt100 would repeat the glyph it drew last, whatever
                    // came between; xterm repeats only the character printed
                    // just before, and the tracker says which, if any
                    // (#756). So vt100 is handed a sequence vte ignores in
                    // place of this one, and the repeats are drawn here.
                    self.feed_staged(&bytes[fed..i]);
                    self.feed(REP_IGNORED);
                    fed = i + 1;
                    if let Some(glyph) = glyph {
                        self.draw_repeated(glyph, count);
                    }
                    None
                }
                SeqEvent::Withheld => {
                    // A CSI xterm does nothing for, which vt100 would carry
                    // out: it is handed a sequence vte ignores in place of
                    // this one, as for `REP`, and the record lists nothing.
                    self.feed_staged(&bytes[fed..i]);
                    self.feed(CSI_IGNORED);
                    fed = i + 1;
                    None
                }
                SeqEvent::StringIgnored => {
                    self.feed_staged(&bytes[fed..=i]);
                    fed = i + 1;
                    self.record_string();
                    None
                }
                SeqEvent::GivenUp => {
                    // vte ignores the character that ended the escape and
                    // would read on for a final byte, so it is handed one:
                    // an ST ends any escape, for both parsers and for the
                    // rewriters ahead of them, and the record lists none
                    // (#931).
                    self.feed_staged(&bytes[fed..=i]);
                    self.feed(b"\x1b\\");
                    fed = i + 1;
                    None
                }
                SeqEvent::Index { next_line } => {
                    // vt100 has no arm for either escape, so it is handed
                    // one vte ignores, and the line feed xterm's
                    // `xtermIndex` is, with a carriage return for NEL. A
                    // line feed is what vt100 scrolls at the bottom margin
                    // by, in both parsers (#816).
                    self.feed_staged(&bytes[fed..i]);
                    self.feed(ESC_IGNORED);
                    fed = i + 1;
                    let scrolls = self.scrolls_at_line_feed();
                    self.cancel_pending_wrap();
                    self.feed(if next_line { b"\r\n" } else { b"\n" });
                    if scrolls {
                        let bottom = self.tracker.bottom_margin();
                        self.fill_rows(bottom, bottom);
                    }
                    None
                }
                // A line feed or a backspace with no wrap pending is vt100's
                // as it is, in the feed with the rest of the read.
                SeqEvent::Motion(motion) if motion.is_control() && self.wrap_settled => None,
                SeqEvent::Motion(motion) => {
                    self.feed_staged(&bytes[fed..i]);
                    fed = i + 1;
                    let row = self.parser.screen().cursor_position().0;
                    let scrolls = motion == Motion::LineFeed && self.scrolls_at_line_feed();
                    self.carry_out(motion, &bytes[i..=i]);
                    self.fill_motion(motion, row, scrolls);
                    None
                }
                SeqEvent::None => None,
                SeqEvent::SyncBegin => {
                    // Stamped here, at the byte that opened the update,
                    // rather than when the read arrived: a read can carry a
                    // whole burst, and stamping per chunk would fold PTY
                    // scheduling into the measurement.
                    self.begin_frame();
                    Some(Stop::UpdateBegun)
                }
            };
            // A carriage return the grid executes leaves no wrap pending,
            // and neither does a line feed or a backspace the arm above
            // settled; any other byte may (#814).
            match byte {
                b'\r' if !self.tracker.mid_sequence() => self.wrap_settled = true,
                0x08 | 0x0a..=0x0c if !self.tracker.mid_sequence() => {}
                _ => self.wrap_settled = false,
            }
            // A CSI with a parameter the application left empty reaches the
            // record with a 0 in its place, so the record is told which,
            // between the bytes before the final byte and that byte (#827).
            // The byte goes alone, so what the record was told ends with
            // it whether or not vt100 reports the CSI: the misread form and
            // a query feed it alone below.
            if let Some(omitted) = omitted.filter(|_| fed <= i) {
                self.feed_staged(&bytes[fed..i]);
                self.parser.callbacks_mut().expect_omitted(omitted);
                fed = i;
                if misread.is_none() && stop.is_none() {
                    self.feed_staged(&bytes[i..=i]);
                    fed = i + 1;
                }
            }
            // A CSI whose first intermediate is `SP` reaches the record
            // without it, so the record is told what vte collected, between
            // the bytes before the final byte and that byte (#764). A query
            // of that shape is the tracker's, below, and never listed. The
            // ones vt100 would carry out, DECSCUSR with a sub-parameter
            // (#804) and a private mode or erase with an intermediate
            // (#958), get a final it reports instead.
            if let (Some(intermediates), None) = (misread, &stop) {
                if fed <= i {
                    self.feed_staged(&bytes[fed..i]);
                    self.parser
                        .callbacks_mut()
                        .expect_misread(intermediates, byte);
                    let fin = if byte == b'q' || intermediates[0] == b'?' {
                        MISREAD_STAND_IN
                    } else {
                        &bytes[i..=i]
                    };
                    self.feed_staged(fin);
                    fed = i + 1;
                }
            }
            if let Some(stop) = stop {
                // A query is the responder's, answered or named, and the
                // record is told so between the bytes before its final
                // byte and that byte, which vt100 dispatches it on: its
                // shape in vte need not be the tracker's (#763). Not when
                // the byte is fed already — it ended an `OSC` vte keeps
                // part of, or completed a kitty upload, neither of which
                // reaches a CSI arm — or the flag would outlive it.
                if matches!(stop, Stop::Query(_)) && fed <= i {
                    self.feed_staged(&bytes[fed..i]);
                    self.parser.callbacks_mut().expect_query();
                    self.feed_staged(&bytes[i..=i]);
                } else {
                    self.feed_staged(&bytes[fed..=i]);
                }
                return Processed {
                    consumed: i + 1,
                    stop: Some(stop),
                };
            }
        }
        self.feed_staged(&bytes[fed..]);
        self.end_origin_mode();
        Processed {
            consumed: bytes.len(),
            stop: None,
        }
    }

    fn snapshot(&self) -> Screen {
        let unsupported = self.parser.callbacks().shapes();
        let unsupported_overflow = self.parser.callbacks().overflow();
        let (bells, visual_bells) = self.bells();
        let screen = self.parser.screen();
        let (rows, cols) = size(screen);
        let mut cells: Vec<Cell> = Vec::with_capacity(usize::from(rows) * usize::from(cols));
        // The shadow grid is the same shape as the primary — vt100's
        // attributes never influence geometry, and the two streams differ
        // only by rewritten SGR — so cell (row, col) means the same in both.
        debug_assert_eq!(
            screen.contents(),
            self.shadow.contents(),
            "the attribute shadow diverged from the primary grid"
        );
        for row in 0..rows {
            for col in 0..cols {
                // In-range lookups on vt100 are always Some; blank fallback
                // keeps this total rather than panicking inside a snapshot.
                let mut converted = screen.cell(row, col).map_or_else(
                    || Cell::new(String::new(), Style::default(), false, false),
                    |cell| convert_cell(cell, self.shadow.cell(row, col)),
                );
                // A wide character's second column is painted in the leading
                // cell's colours, so it carries the leading cell's style.
                // vt100 leaves the placeholder unstyled, which split every
                // highlight over CJK or emoji into two spans with a hole
                // (#218) — the same shape as the shadow recovery: upstream
                // drops it, the snapshot restores it.
                if col > 0 && converted.is_wide_continuation() {
                    if let Some(lead) = cells.last() {
                        converted = Cell::new(String::new(), *lead.style(), false, true);
                    }
                }
                cells.push(converted);
            }
        }
        let (cursor_row, cursor_col) = self.cursor_position();
        let state = TermState {
            title: self.tracker.title(),
            alternate_screen: screen.alternate_screen(),
            bracketed_paste: screen.bracketed_paste(),
            application_cursor: screen.application_cursor(),
            mouse: self.tracker.mouse_protocol(),
            mouse_modes: self.tracker.mouse_tracking(),
            clipboard: self.tracker.clipboard(),
            bells,
            focus_events: self.tracker.focus_events(),
            cursor_style: self.tracker.cursor_style(),
            links: self.tracker.links(),
            graphics: GraphicsSeen::new(self.tracker.graphics(), Arc::clone(&self.graphics)),
            // Filled in by the terminal, which owns the frame count.
            repaints: 0,
            scrollback: self.history.shared(),
            scrollback_cells: self.history_cells.as_ref().map(RowLog::shared),
            // The backend's own record of a soft wrap, per row (#265).
            wrapped: (0..rows).map(|row| screen.row_wrapped(row)).collect(),
            insert_mode: self.tracker.insert_mode(),
            unsupported,
            unsupported_overflow,
            visual_bells,
        };
        Screen::from_parts(
            cols,
            rows,
            cursor_row,
            cursor_col,
            !screen.hide_cursor(),
            cells,
            state,
        )
    }

    fn reported_position(&self) -> (u16, u16) {
        // The inherent method, which `snapshot` uses too, so a reply and a
        // snapshot cannot disagree — #401's clamp included. A cursor above
        // the margin under origin mode — a `DECRC` can put it there — has
        // no row to count; xterm would report zero or less, and the
        // margin's own row is the nearest a `CUP` can reach.
        let (row, col) = Vt100Emulator::cursor_position(self);
        (row.saturating_sub(self.tracker.report_origin_row()), col)
    }

    fn size(&self) -> (u16, u16) {
        size(self.parser.screen())
    }

    fn mid_sequence(&self) -> bool {
        self.tracker.mid_sequence()
    }

    fn open_sequence(&self) -> Option<String> {
        self.tracker.open_sequence()
    }

    fn ends_unheeded(&self) -> Option<&str> {
        // The rewriters may hold the start of the next sequence back.
        (self.ends_unheeded && !self.tracker.mid_sequence())
            .then(|| self.parser.callbacks().newest())
    }

    fn in_sync_update(&self) -> bool {
        self.tracker.in_sync_update()
    }

    fn updates_begun(&self) -> u64 {
        self.updates_begun
    }

    fn frame_ends_ahead(&self, bytes: &[u8]) -> u64 {
        // The scan starts where a frame end leaves the tracker: in ground,
        // with no update open.
        if self.tracker.mid_sequence() || self.tracker.in_sync_update() {
            return 0;
        }
        super::lookahead::frame_ends_ahead(bytes)
    }

    fn update_ends_in(&self, bytes: &[u8]) -> bool {
        // The scan starts where a Begin leaves the tracker: in ground, with
        // an update open.
        !self.tracker.mid_sequence()
            && self.tracker.in_sync_update()
            && super::lookahead::update_ends_in(bytes)
    }

    fn keep_picture(&mut self) {
        self.kept = Some(Picture::keep(
            self.parser.screen(),
            self.shadow.screen(),
            size(self.parser.screen()),
            self.picture_cursor(),
            &self.hot_rows,
        ));
    }

    fn forget_picture(&mut self) {
        self.kept = None;
        self.hot_rows.clear();
    }

    fn picture_changed(&mut self, whole: bool) -> bool {
        let cursor = self.picture_cursor();
        let Some(kept) = &mut self.kept else {
            return false;
        };
        let change = kept.differs(
            self.parser.screen(),
            self.shadow.screen(),
            size(self.parser.screen()),
            cursor,
            whole,
        );
        if let Some(Change::Row(row)) = change {
            self.hot_rows.retain(|&hot| hot != row);
            self.hot_rows.insert(0, row);
            self.hot_rows.truncate(HOT_ROWS);
        }
        change.is_some()
    }

    fn bells(&self) -> (u64, u64) {
        (self.tracker.bells(), self.parser.callbacks().visual_bells())
    }

    fn drawn(&self) -> u64 {
        self.tracker.printed_count() + self.images_shown
    }

    fn has_shown(&self) -> bool {
        self.tracker.printed_text() || self.images_shown > 0
    }

    fn input_modes(&self) -> InputModes {
        let screen = self.parser.screen();
        InputModes {
            // The tracker's, not vt100's: vt100 goes on reporting after a
            // reset of a tracking mode other than the one in force, where
            // xterm stops (#693).
            mouse: self.tracker.mouse_protocol(),
            // The tracker's too: vt100 does not implement 1015, and so
            // cannot say when it replaced or cleared the others (#640).
            mouse_encoding: self.tracker.mouse_encoding(),
            bracketed_paste: screen.bracketed_paste(),
            application_cursor: screen.application_cursor(),
            focus_events: self.tracker.focus_events(),
        }
    }

    fn mode_state(&self, mode: u32) -> ModeState {
        let screen = self.parser.screen();
        let on = |set: bool| {
            if set {
                ModeState::Set
            } else {
                ModeState::Reset
            }
        };
        // Only modes whose state we hold exactly.
        match mode {
            // Synchronized output. Answering at all is the point: an
            // application that probes before bracketing its repaints can
            // then use it, which is what makes wait_frame work against
            // programs we haven't modified.
            2026 => on(self.tracker.in_sync_update()),
            1 => on(screen.application_cursor()),
            25 => on(!screen.hide_cursor()),
            47 | 1047 | 1049 => on(screen.alternate_screen()),
            2004 => on(screen.bracketed_paste()),
            // Origin mode, which the tracker follows per screen as vt100
            // holds it, and the position report reads (#689). It was "not
            // recognized" though the state was held (#830).
            6 => on(self.tracker.origin_mode()),
            // Autowrap, which is always on: vt100 has no way to turn it off,
            // and a `CSI ? 7 l` is listed as unsupported.
            7 => ModeState::PermanentlySet,
            // The blink half of the cursor's style; a cursor nobody spoke
            // of does not blink, xterm's default (#933).
            12 => on(cursor_blinks(self.tracker.cursor_style()) == Some(true)),
            // Tracked by termlens itself, so the state is exact — which is
            // what the honesty rule requires before answering.
            1004 => on(self.tracker.focus_events()),
            1005 => on(self.tracker.mouse_encoding() == MouseEncoding::Utf8),
            1006 => on(self.tracker.mouse_encoding() == MouseEncoding::Sgr),
            1015 => on(self.tracker.mouse_encoding() == MouseEncoding::Urxvt),
            // The mouse tracking modes, each on its own evidence: the
            // tracker keeps the set the application asked for (#151). vt100
            // collapses the four into one value, so before this a probe for
            // `1002` while `1003` was also on had to answer "not
            // recognized" — the only honest reply to a question the state
            // could not answer, and one crossterm's three-at-once enable
            // provoked on every run.
            9 => on(self.tracker.mouse_tracking().contains(MouseMode::Press)),
            1000 => on(self
                .tracker
                .mouse_tracking()
                .contains(MouseMode::PressRelease)),
            1002 => on(self
                .tracker
                .mouse_tracking()
                .contains(MouseMode::ButtonMotion)),
            1003 => on(self.tracker.mouse_tracking().contains(MouseMode::AnyMotion)),
            _ => ModeState::NotRecognized,
        }
    }

    /// As xterm's `do_ansi_rqm` answers (misc.c 5408-5454), where termlens
    /// does what xterm does. Only insert mode was answered, and every
    /// other mode "not recognized", where xterm answers twenty of them.
    fn ansi_mode_state(&self, mode: u32) -> ModeState {
        match mode {
            // Insert mode, which the tracker keeps and the emulator
            // carries out (#261).
            4 => {
                if self.tracker.insert_mode() {
                    ModeState::Set
                } else {
                    ModeState::Reset
                }
            }
            // GATM, SRTM, VEM, HEM, PUM and FEAM to EBM, which xterm knows
            // and never sets, and CRM, which it answers reset however it
            // was asked.
            1 | 5 | 7 | 10 | 11 | 13..=19 => ModeState::PermanentlyReset,
            3 => ModeState::Reset,
            // KAM, SRM and LNM, which xterm keeps and termlens does not
            // model: it carries out xterm's defaults whatever the
            // application sets, which `unsupported()` lists, so that is
            // what it reports. The keyboard is never locked (KAM reset),
            // nothing sent is echoed to the grid (SRM set, xterm's default
            // and what its `RIS` restores, charproc.c 11738 and 14450),
            // and a line feed is no new line (LNM reset).
            2 | 20 => ModeState::Reset,
            12 => ModeState::Set,
            _ => ModeState::NotRecognized,
        }
    }

    fn set_size(&mut self, rows: u16, cols: u16) {
        // While the alternate screen is up the main grid is resized too,
        // out of sight, and every accessor reads the grid on display: the
        // rows it pushed were read only once it was back, at the width it
        // had then, and a row pulled back and pushed again kept the text it
        // was first copied with (#678). So the main grid is put on display
        // for the resize, copied from and captured as when it is up, and
        // hidden again. `CSI ? 47 l` and `h` switch vt100's grids and do
        // nothing else; being bytes, they go to both parsers only between
        // sequences, and inside one the resize is settled when the main
        // screen is back, as before.
        let behind = self.parser.screen().alternate_screen() && !self.tracker.mid_sequence();
        // xterm's `ScreenResize` (screen.c 2217) keeps the wrap flag: it
        // clamps the cursor's column with `set_cur_col`, a plain store, so
        // the next character starts the next row whatever the new size.
        // vt100 clamps its cursor to the last column, which cancels a wrap
        // it keeps a column past it (#814). Read here, put back below.
        let (wrapped, old_size, old_row, grid) = {
            let screen = self.parser.screen();
            let (row, col) = screen.cursor_position();
            let old_size = size(screen);
            (
                col >= old_size.1,
                old_size,
                row,
                usize::from(screen.alternate_screen()),
            )
        };
        // Each grid's cursor save moves with its cursor, so the rows the
        // cursor of the grid behind moves are read too: the main grid's as
        // it is resized on display, and the alternate grid's, when a save
        // there must move with it, by putting it on display before and
        // after. Inside a sequence neither can be read.
        let read_alternate = grid == 0
            && !self.tracker.mid_sequence()
            && (self.lent[1].is_some() || self.pending_saves[1].is_some());
        let alternate_from = read_alternate.then(|| self.alternate_cursor_row());
        if behind {
            self.parser.process(SHOW_MAIN_GRID);
            self.shadow.feed_verbatim(SHOW_MAIN_GRID);
        }
        let main_from = behind.then(|| self.parser.screen().cursor_position().0);
        self.copy_rows_a_resize_pushes(rows);
        // The parser's own resize, not the screen's: it reports each row it
        // drops off the front of a full history, which the capture below
        // counts on (#671). The shadow keeps no count and needs none. Both
        // are resized the same way, so their grids stay in step.
        resize_as_xterm(&mut self.parser, rows, cols);
        self.shadow.set_size(rows, cols);
        let cleared = self.tracker.set_size(rows, cols);
        for (owed, cleared) in self.origin_owed.iter_mut().zip(cleared) {
            *owed |= cleared;
        }
        // A resize can push rows into history on its own, drop rows from
        // its front, or pull rows back out of it.
        self.capture_scrolled_rows();
        let main_to = behind.then(|| self.parser.screen().cursor_position().0);
        if behind {
            self.parser.process(SHOW_ALTERNATE_GRID);
            self.shadow.feed_verbatim(SHOW_ALTERNATE_GRID);
        }
        let alternate_to = read_alternate.then(|| self.alternate_cursor_row());
        let (row, col) = self.parser.screen().cursor_position();
        let (rows, cols) = size(self.parser.screen());
        let mut moved = [main_from.zip(main_to), alternate_from.zip(alternate_to)];
        moved[grid] = Some((old_row, row));
        for (grid, moved) in moved.into_iter().enumerate() {
            self.resize_save(grid, old_size, (rows, cols), moved);
        }
        // Origin mode first, which homes the cursor and puts it back where
        // vt100's resize left it, on the last column at most.
        self.end_origin_mode();
        // The wrap goes back as the last column drawn again, or stood in
        // for when it is blank, on a screen no wider: on a wider one
        // xterm's cursor stays on the old last column with the wrap
        // pending, which vt100 cannot hold, and is left where vt100 puts it
        // (LIMITATIONS). Bytes, so not inside a sequence, which they would
        // cut.
        if wrapped && col < cols && cols <= old_size.1 && !self.tracker.mid_sequence() {
            self.feed(format!("\x1b[{}d", row + 1).as_bytes());
            self.redraw_last_column(row);
        }
    }
}

/// What `DECSTR` resets of the state vt100 holds, as the sequences vt100
/// understands, following xterm's soft reset: cursor keys back to normal
/// (`DECCKM`), the cursor visible (`DECTCEM`), the rendition cleared
/// (`SGR 0`), the margins and origin mode cleared (`DECSTBM`, `DECOM`), and
/// the cursor saved at home with all of that (`DECSC`), which is where
/// xterm leaves its saved cursor. [`Vt100Emulator::soft_reset`] then puts
/// the cursor back.
///
/// Mouse tracking and its encoding, bracketed paste and the alternate
/// screen are left alone, as xterm leaves them: it resets the mouse modes
/// and bracketed paste only on `RIS` (#687). The keypad mode is not replayed, since nothing on
/// `Screen` reads it and a replay nothing can check is a claim nothing can
/// catch.
const SOFT_RESET_REPLAY: &[u8] = b"\x1b[?1l\x1b[?25h\x1b[0m\x1b[r\x1b[?6l\x1b7";

/// Build a [`Cell`] from the primary grid cell and its shadow counterpart,
/// whose bold/italic/underline flags are this cell's
/// blink/conceal/strikethrough (see `emu/shadow.rs`).
fn convert_cell(cell: &::vt100::Cell, shadow: Option<&::vt100::Cell>) -> Cell {
    let style = Style {
        fg: convert_color(cell.fgcolor()),
        bg: convert_color(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        reverse: cell.inverse(),
        blink: shadow.is_some_and(::vt100::Cell::bold),
        conceal: shadow.is_some_and(::vt100::Cell::italic),
        strikethrough: shadow.is_some_and(::vt100::Cell::underline),
    };
    Cell::new(
        restore_replacement(cell.contents()).into_owned(),
        style,
        cell.is_wide(),
        cell.is_wide_continuation(),
    )
}

/// A byte that draws: not a C0 control, not DEL, not ESC. Continuation
/// bytes of a multi-byte character count, so a run is measured whole.
fn is_printable(b: u8) -> bool {
    b >= 0x20 && b != 0x7f
}

/// What the reader substitutes for a byte it could not decode (`utf8.rs`).
const REPLACEMENT: &str = "\u{FFFD}";
/// What the grid is fed in its place. vt100's `print` drops U+FFFD outright
/// (0.16 through 0.18, `perform.rs`), so the replacement would vanish as the
/// invalid byte did (#217). U+FDD0 is a Unicode noncharacter — reserved for
/// internal use like this, never for interchange, so no application has any
/// business emitting one — and vt100 draws it as an ordinary width-1 cell.
/// The snapshot puts U+FFFD back wherever it appears.
const STAND_IN: &str = "\u{FDD0}";

/// `bytes` with every encoded U+FFFD swapped for the stand-in, allocating
/// only when there is one to swap. A stop never falls inside a character,
/// so the three bytes always arrive in one feed.
fn stand_in_for_replacement(bytes: &[u8]) -> Cow<'_, [u8]> {
    let from = REPLACEMENT.as_bytes();
    if !bytes.windows(from.len()).any(|window| window == from) {
        return Cow::Borrowed(bytes);
    }
    let to = STAND_IN.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Cow::Owned(out)
}

/// Grid text as the snapshot reports it, and an unsupported entry's text
/// as the record keeps it: the stand-in reads as U+FFFD again.
pub(super) fn restore_replacement(text: &str) -> Cow<'_, str> {
    if text.contains(STAND_IN) {
        Cow::Owned(text.replace(STAND_IN, REPLACEMENT))
    } else {
        Cow::Borrowed(text)
    }
}

fn convert_color(color: ::vt100::Color) -> Color {
    match color {
        ::vt100::Color::Default => Color::Default,
        ::vt100::Color::Idx(i) => Color::Indexed(i),
        ::vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// vt100 0.18 takes and returns sizes as `NonZeroU16`. termlens never asks
/// for a zero dimension (the builder's floor is 2, a parsed screen's 1), so
/// the clamp to 1 never fires; it keeps the conversion total.
pub(super) fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// The screen's `(rows, cols)` as plain numbers.
fn size(screen: &::vt100::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

/// Put vt100's main grid on display, and back: `CSI ? 47 l` and `h`, which
/// in vt100 switch grids and change nothing else — no clear, no cursor
/// save — whether `47` or `1049` put the alternate screen up.
const SHOW_MAIN_GRID: &[u8] = b"\x1b[?47l";
const SHOW_ALTERNATE_GRID: &[u8] = b"\x1b[?47h";

/// Where a resize of a grid from `old` to `new` (rows, columns) moves a
/// cursor save at `at`, given the rows the grid's cursor moved from and to.
/// The row moves as vt100's `Grid::set_size` moves the save in its slot,
/// by the rows the cursor moved: up by the rows a shorter grid pushed,
/// clamped to its last row, or down by the rows a taller one pulled back.
/// The column goes onto the last column at most, but for a save pending
/// wrap, a column past the last, which stays pending at the new width, as
/// xterm's save keeps its wrap flag. A resize to the size it has moves
/// nothing.
fn resized_save(
    at: (u16, u16),
    old: (u16, u16),
    new: (u16, u16),
    (from, to): (u16, u16),
) -> (u16, u16) {
    if old == new {
        return at;
    }
    let row = if new.0 < old.0 {
        at.0.saturating_sub(from.saturating_sub(to))
    } else {
        at.0.saturating_add(to.saturating_sub(from))
    };
    let col = if at.1 >= old.1 {
        new.1
    } else {
        at.1.min(new.1 - 1)
    };
    (row.min(new.0 - 1), col)
}

/// Resize `parser` to `rows` by `cols` as xterm's `ScreenResize`
/// (screen.c) does: a taller main screen moves down by
/// `Min(nrow - oldrow, savedlines)`, the rows its history holds, pulling
/// them back, and the rest of the new rows go below (#684).
///
/// vt100 moves it down by `min(diff, rows that ever scrolled off)`, which
/// counts the rows a bounded history has dropped, every row with
/// `scrollback(0)`, and fills the top with blank rows for them; the cursor
/// and the saved cursor move down with it. So a taller resize is made in
/// two steps: first by the rows the history holds, which vt100 pulls back
/// whole, leaving it empty; then, with the count of rows that scrolled off
/// cleared — which an empty history makes the only thing `clear_scrollback`
/// changes — by the rest, which vt100 adds below.
///
/// The alternate screen keeps no history and always grows below. Both
/// grids are resized together, and the history read and cleared is the
/// grid's on display, so the caller puts the main grid on display first
/// (`set_size`, with [`SHOW_MAIN_GRID`]); with the alternate one still up,
/// the main grid behind it is resized as vt100 resizes it.
pub(super) fn resize_as_xterm<CB: ::vt100::Callbacks>(
    parser: &mut ::vt100::Parser<CB>,
    rows: u16,
    cols: u16,
) {
    let (old_rows, _) = size(parser.screen());
    if rows > old_rows && !parser.screen().alternate_screen() {
        let held = u16::try_from(parser.screen().scrollback_len()).unwrap_or(u16::MAX);
        if held < rows - old_rows {
            parser.set_size(nz(old_rows + held), nz(cols));
            parser.screen_mut().clear_scrollback();
        }
    }
    parser.set_size(nz(rows), nz(cols));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed a whole stream, looping across frame-boundary stops.
    fn feed_all(emu: &mut Vt100Emulator, bytes: &[u8]) {
        let mut off = 0;
        while off < bytes.len() {
            off += emu.process(&bytes[off..]).consumed;
        }
    }

    fn emu_with_size(rows: u16, cols: u16, bytes: &[u8]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(rows, cols, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, bytes);
        emu
    }

    fn emu_with(bytes: &[u8]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, bytes);
        emu
    }

    #[test]
    fn renders_plain_text_into_the_grid() {
        let emu = emu_with(b"hi\r\nthere");
        let screen = emu.snapshot();
        assert_eq!(screen.size(), (10, 4));
        assert_eq!(screen.text(), "hi\nthere\n\n");
        assert_eq!(screen.cursor(), (1, 5, true));
    }

    #[test]
    fn positions_wide_characters_with_continuations() {
        let emu = emu_with("汉x".as_bytes());
        let screen = emu.snapshot();
        let wide = screen.cell(0, 0).unwrap();
        assert!(wide.is_wide());
        assert_eq!(wide.contents(), "汉");
        assert!(screen.cell(0, 1).unwrap().is_wide_continuation());
        assert_eq!(screen.find("x"), Some((0, 2)));
    }

    #[test]
    fn a_wide_characters_continuation_carries_the_leading_cells_style() {
        // `ab汉cd` on one background: six columns, one span, no hole at the
        // continuation column (#218).
        let screen = emu_with(b"\x1b[48;2;30;30;46mab\xe6\xb1\x89cd\x1b[0m").snapshot();
        let bg = Color::Rgb(30, 30, 46);
        assert!(screen.cell(0, 3).unwrap().is_wide_continuation());
        for col in 0..6 {
            assert_eq!(screen.cell(0, col).unwrap().style().bg, bg, "col {col}");
        }
        let styled = screen.with_styles().to_string();
        assert!(styled.contains("0: 0-5 bg=#1e1e2e"), "{styled}");
        assert_eq!(screen.cell(0, 6).unwrap().style(), &Style::default());
    }

    #[test]
    fn a_replacement_character_is_drawn_like_any_other() {
        // The reader turns invalid UTF-8 into U+FFFD (#217); the grid has to
        // show it, or the byte is as invisible as before.
        let screen = emu_with("caf\u{FFFD} done".as_bytes()).snapshot();
        assert_eq!(screen.row_text(0).trim_end(), "caf\u{FFFD} done");
        assert_eq!(screen.cell(0, 3).unwrap().contents(), "\u{FFFD}");
        assert_eq!(screen.find("done"), Some((0, 5)));

        // Scrolled into history, it is still U+FFFD — never the stand-in.
        let mut emu = Vt100Emulator::new(4, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(
            &mut emu,
            "caf\u{FFFD} done\r\n1\r\n2\r\n3\r\n4\r\n5".as_bytes(),
        );
        let screen = emu.snapshot();
        let history = screen.scrollback_text();
        assert!(history.contains("caf\u{FFFD} done"), "{history:?}");
        assert!(
            !screen.full_text().contains(STAND_IN),
            "{}",
            screen.full_text()
        );
    }

    /// An `OSC` holding U+FFFD — or invalid UTF-8, which the reader turns
    /// into it — is listed with U+FFFD, as the title and the grid show it,
    /// and not with the stand-in the parsers are fed (#761). The two are
    /// the same length, so an entry cut at the bound is cut where it was.
    #[test]
    fn an_osc_holding_a_replacement_character_is_listed_with_it() {
        let s =
            emu_with("\x1b]777;notify;caf\u{FFFD}\x07\x1b]2;caf\u{FFFD}\x07".as_bytes()).snapshot();
        assert_eq!(s.unsupported(), ["^[]777;notify;caf\u{FFFD}"]);
        assert_eq!(s.title(), "caf\u{FFFD}");
        let s = emu_with("\x1b]1;\u{FFFD}\x07".as_bytes()).snapshot();
        assert_eq!(s.unsupported(), ["^[]1;\u{FFFD}"]);
        // Straddling the 64-byte bound, and just inside it.
        for pad in [57, 58, 60] {
            let content = format!("9;{}\u{FFFD}\u{FFFD}", "x".repeat(pad));
            let s = emu_with(format!("\x1b]{content}\x07").as_bytes()).snapshot();
            let mut end = content.len().min(super::super::unhandled::MAX_STRING_SHAPE);
            while !content.is_char_boundary(end) {
                end -= 1;
            }
            let cut = if end < content.len() { "…" } else { "" };
            assert_eq!(
                s.unsupported(),
                [format!("^[]{}{cut}", &content[..end]).as_str()],
                "pad {pad}"
            );
        }
    }

    /// vte keeps sixteen of an `OSC`'s parameters and drops the rest, and
    /// the tracker reads the whole string. A palette query for eight
    /// colours or more was named in a timeout and listed as well, since the
    /// record read vte's sixteenth parameter as the last; and any `OSC` cut
    /// there was listed with no `…` to say so, so two that differ only past
    /// it were one entry (#762). Whole, split at every character, and
    /// terminated by BEL or ST.
    #[test]
    fn an_osc_past_vtes_sixteen_parameters_is_read_whole() {
        let palette = |colours: u32| -> String {
            (0..colours).map(|n| format!(";{n};?")).collect::<String>()
        };
        let numbers = |count: u32| -> String { (1..count).map(|n| format!(";{n}")).collect() };
        let cases: Vec<(String, Vec<String>, usize)> = vec![
            // Nine colours: named, never listed.
            (format!("\x1b]4{}\x07", palette(9)), vec![], 1),
            (format!("\x1b]4{}\x1b\\", palette(9)), vec![], 1),
            // Seven: as before.
            (format!("\x1b]4{}\x07", palette(7)), vec![], 1),
            // Seventeen parameters that ask nothing: the sixteen vte kept,
            // and the cut.
            (
                format!("\x1b]777{}\x07", numbers(17)),
                vec![format!("^[]777{}…", numbers(16))],
                0,
            ),
            // Sixteen: whole, as before.
            (
                format!("\x1b]777{}\x07", numbers(16)),
                vec![format!("^[]777{}", numbers(16))],
                0,
            ),
            // A palette set past the sixteenth parameter stays listed.
            (
                format!("\x1b]4{};9;rgb:1/2/3\x07", palette(8)),
                vec![format!("^[]4{}…", &palette(8)[..30])],
                0,
            ),
        ];
        for (stream, listed, named) in &cases {
            for cut in (0..stream.len()).filter(|&cut| stream.is_char_boundary(cut)) {
                let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                let mut stops = 0;
                for piece in [&stream[..cut], &stream[cut..]] {
                    let mut off = 0;
                    while off < piece.len() {
                        let processed = emu.process(&piece.as_bytes()[off..]);
                        stops += usize::from(processed.stop.is_some());
                        off += processed.consumed;
                    }
                }
                let s = emu.snapshot();
                let shapes: Vec<String> = s.unsupported().iter().map(String::from).collect();
                assert_eq!(&shapes, listed, "{stream:?} cut at {cut}");
                assert_eq!(stops, *named, "{stream:?} cut at {cut}");
            }
        }
    }

    #[test]
    fn captures_sgr_styles() {
        let emu = emu_with(b"\x1b[1;3;4;7;31mX\x1b[0m");
        let screen = emu.snapshot();
        let style = *screen.cell(0, 0).unwrap().style();
        assert!(style.bold && style.italic && style.underline && style.reverse);
        assert_eq!(style.fg, Color::Indexed(1));
        assert_eq!(screen.cell(0, 1).unwrap().style(), &Style::default());
    }

    #[test]
    fn bold_and_dim_are_one_intensity_state_and_the_last_write_wins() {
        // Documented on `Style::bold` and `Style::dim` (#225): the backend
        // keeps one intensity, so a cell never reports both, and SGR 22
        // clears whichever is set.
        let screen = emu_with(b"\x1b[1;2mA\x1b[0m\x1b[2;1mB\x1b[0m\x1b[1m\x1b[22mC").snapshot();
        let style = |col| *screen.cell(0, col).unwrap().style();
        assert!(!style(0).bold && style(0).dim, "ESC[1;2m: {:?}", style(0));
        assert!(style(1).bold && !style(1).dim, "ESC[2;1m: {:?}", style(1));
        assert!(
            !style(2).bold && !style(2).dim,
            "ESC[1m ESC[22m: {:?}",
            style(2)
        );
    }

    #[test]
    fn blink_conceal_and_strikethrough_reach_the_cells() {
        // The three attributes vt100 drops. Recovered via the shadow parser
        // (see `emu/shadow.rs`).
        let emu = emu_with(b"\x1b[5mB\x1b[0m\x1b[8mC\x1b[0m\x1b[9mS\x1b[0mp");
        let s = emu.snapshot();
        let style = |col| *s.cell(0, col).unwrap().style();

        assert!(style(0).blink && !style(0).conceal && !style(0).strikethrough);
        assert!(style(1).conceal && !style(1).blink && !style(1).strikethrough);
        assert!(style(2).strikethrough && !style(2).blink && !style(2).conceal);
        // And a plain cell after the reset carries none of them.
        assert_eq!(style(3), Style::default());
    }

    #[test]
    fn the_new_attributes_coexist_with_the_old_ones() {
        // A real bold must not read as a blink, and vice versa: the two
        // parsers must not leak into each other.
        let emu = emu_with(b"\x1b[1;31mA\x1b[0m\x1b[5mB\x1b[0m\x1b[1;5;4mC");
        let s = emu.snapshot();
        let a = *s.cell(0, 0).unwrap().style();
        assert!(a.bold && !a.blink);
        assert_eq!(a.fg, Color::Indexed(1));

        let b = *s.cell(0, 1).unwrap().style();
        assert!(b.blink && !b.bold);

        let c = *s.cell(0, 2).unwrap().style();
        assert!(c.bold && c.blink && c.underline && !c.strikethrough);
    }

    #[test]
    fn each_attribute_has_its_own_reset() {
        let emu = emu_with(b"\x1b[5;8;9mX\x1b[25mY\x1b[28mZ\x1b[29mW");
        let s = emu.snapshot();
        let style = |col| *s.cell(0, col).unwrap().style();

        let x = style(0);
        assert!(x.blink && x.conceal && x.strikethrough);
        let y = style(1);
        assert!(!y.blink && y.conceal && y.strikethrough);
        let z = style(2);
        assert!(!z.blink && !z.conceal && z.strikethrough);
        assert_eq!(style(3), Style::default());
    }

    #[test]
    fn a_palette_colour_is_never_mistaken_for_an_attribute() {
        // `38;5;196` selects palette entry 196. Reading its `5` as blink
        // would mark a whole run with an attribute the application never
        // set — and 256-colour output is everywhere.
        let emu = emu_with(b"\x1b[38;5;196mX\x1b[0m\x1b[38;2;0;8;9mY");
        let s = emu.snapshot();
        let x = *s.cell(0, 0).unwrap().style();
        assert_eq!(x.fg, Color::Indexed(196));
        assert!(!x.blink && !x.conceal && !x.strikethrough);

        let y = *s.cell(0, 1).unwrap().style();
        assert_eq!(y.fg, Color::Rgb(0, 8, 9));
        assert!(!y.conceal && !y.strikethrough);
    }

    /// vt100 gives up on the whole SGR at an extended colour whose index or
    /// channel does not fit a byte, so every parameter after it was lost,
    /// and nothing was listed. xterm's `parse_extended_colors`
    /// (charproc.c 2122) consumes the colour's values, leaves the colour as
    /// it was, and goes on to the next parameter (#823). Whole and split at
    /// every byte.
    #[test]
    fn an_out_of_range_colour_is_ignored_and_the_rest_of_the_sgr_applies() {
        for (sgr, bold, underline) in [
            ("\x1b[38;5;256;1m", true, false),
            ("\x1b[38;2;300;0;0;1m", true, false),
            ("\x1b[48;5;999;4m", false, true),
            ("\x1b[38:5:256;1m", true, false),
            ("\x1b[38:2::0:0:256;4m", false, true),
            ("\x1b[1;48;2;0;65535;0m", true, false),
            ("\x1b[38;5;99999;4;48;5;256;1m", true, true),
            // Nothing but the colour: nothing changes, not even a reset.
            ("\x1b[38;5;256m", false, false),
        ] {
            let stream = format!("\x1b[31;42m{sgr}X");
            let (whole, bytewise) = whole_and_bytewise(2, 10, 0, stream.as_bytes());
            for emu in [whole, bytewise] {
                let s = emu.snapshot();
                let style = *s.cell(0, 0).unwrap().style();
                assert_eq!(
                    (style.bold, style.underline),
                    (bold, underline),
                    "{sgr:?}: {style:?}"
                );
                assert_eq!(style.fg, Color::Indexed(1), "{sgr:?}");
                assert_eq!(style.bg, Color::Indexed(2), "{sgr:?}");
                assert!(s.unsupported().is_empty(), "{sgr:?}: {:?}", s.unsupported());
            }
        }
    }

    /// xterm's `parse_extended_colors` (charproc.c 2122-2165) reads an
    /// extended colour with sub-parameters in more spellings than vt100:
    /// the form and its values in the parameter after the `38`, with or
    /// without a colour-space id, and a colour-space id in the colon form
    /// whatever it is. vt100 ignored the one-parameter spellings it does not
    /// read, and gave up on the whole SGR at the two-parameter ones, losing
    /// the bold and the blink after them too, and listed the sequence. An
    /// index past a byte drops the colour alone; a form xterm reads no
    /// colour from is skipped and listed. Whole and split at every byte.
    #[test]
    fn every_extended_colour_spelling_xterm_reads_applies_with_the_rest_of_the_sgr() {
        let (none, rgb) = (Color::Default, Color::Rgb(1, 2, 3));
        for (sgr, fg, bg, listed) in [
            ("\x1b[38;5:100;1;5m", Color::Indexed(100), none, false),
            ("\x1b[48;2:1:2:3;1;5m", none, rgb, false),
            ("\x1b[38;2::1:2:3;1;5m", rgb, none, false),
            ("\x1b[38;2:9:1:2:3;1;5m", rgb, none, false),
            ("\x1b[38:2:0:1:2:3;1;5m", rgb, none, false),
            ("\x1b[48:5:7:9;1;5m", none, Color::Indexed(7), false),
            ("\x1b[1;48;5:;5m", none, Color::Indexed(0), false),
            ("\x1b[38;5:300;1;5m", none, none, false),
            ("\x1b[38;3:1;1;5m", none, none, true),
            ("\x1b[48;2:1:2;1;5m", none, none, true),
        ] {
            let stream = format!("{sgr}X");
            let (whole, bytewise) = whole_and_bytewise(2, 10, 0, stream.as_bytes());
            for emu in [whole, bytewise] {
                let s = emu.snapshot();
                let style = *s.cell(0, 0).unwrap().style();
                assert_eq!((style.fg, style.bg), (fg, bg), "{sgr:?}: {style:?}");
                assert!(style.bold && style.blink, "{sgr:?}: {style:?}");
                assert_eq!(s.unsupported().len(), usize::from(listed), "{sgr:?}");
            }
        }
    }

    /// After `38` or `48` xterm reads the next parameter as the colour's
    /// form. When it is not `5` or `2`, `parse_extended_colors` needs no
    /// value (`extended_colors_limit`), drops that parameter alone, and the
    /// SGR goes on after it (#956). vt100 gave up on the rest of the SGR,
    /// and the shadow took the form for an attribute. The numbers are
    /// compared as numbers, so `05` is `5`. Whole and split at every byte.
    #[test]
    fn a_colour_of_another_form_is_skipped_with_the_form_alone() {
        for (sgr, styles, listed) in [
            ("38;1;31", "0: 0 fg=1", true),
            ("38;3;1", "0: 0 bold", true),
            ("48;9;4", "0: 0 underline", true),
            // The form is not carried out either: no reset, no blink. One
            // left empty is 0, and one that is a colour's code is a form.
            ("1;9;38;0;4", "0: 0 bold underline strikethrough", true),
            ("9;48;;1", "0: 0 bold strikethrough", true),
            ("38;38;5;1", "0: 0 bold blink", true),
            ("38;25;5;48;8;7", "0: 0 blink reverse", true),
            ("4;48;9", "0: 0 underline", true),
            // In other digits, the forms that are read.
            ("38;05;9;1", "0: 0 fg=9 bold", false),
            ("038;005;256;1", "0: 0 bold", false),
            ("48;02;1;2;300;4", "0: 0 underline", false),
            ("038:02::1:2:3;4", "0: 0 fg=#010203 underline", false),
            ("48;05:9;1", "0: 0 bg=9 bold", false),
            // Values that look like a colour's code: `58;5;9` was taken for
            // an underline colour, and the whole colour was lost.
            ("38;2;58;5;9", "0: 0 fg=#3a0509", false),
            ("48;2;1;2;58;5", "0: 0 bg=#01023a blink", false),
            ("38;5;58;2", "0: 0 fg=58 dim", false),
            ("38;5;48;1", "0: 0 fg=48 bold", false),
            // An underline colour, whose values are no attributes.
            ("58;05;3", "(none)", true),
            ("058;5;3", "(none)", true),
            ("58;02;1;5;9;4", "0: 0 underline", true),
            // xterm has no `58`, and a form it might have is an attribute.
            ("58;9;4", "0: 0 underline strikethrough", true),
        ] {
            let stream = format!("\x1b[{sgr}mX");
            assert_eq!(styles_of(2, 10, &stream), styles, "{sgr:?}");
            let s = emu_with(stream.as_bytes()).snapshot();
            let entry = format!("^[[{sgr}m");
            let expected = if listed { vec![entry.as_str()] } else { vec![] };
            assert_eq!(s.unsupported(), &expected[..], "{sgr:?}");
        }
    }

    #[test]
    fn colon_form_rgb_colours_match_semicolon_form() {
        let emu = emu_with(b"\x1b[38;2;10;20;30mA\x1b[0m\x1b[38:2::10:20:30mB");
        let s = emu.snapshot();
        assert_eq!(s.cell(0, 0).unwrap().style().fg, Color::Rgb(10, 20, 30));
        assert_eq!(s.cell(0, 1).unwrap().style().fg, Color::Rgb(10, 20, 30));
    }

    #[test]
    fn colon_form_colours_support_optional_colour_space_and_chunking() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        emu.feed(b"\x1b[38:2:10:");
        emu.feed(b"20:30mA\x1b[48:5:196mB");
        let s = emu.snapshot();

        let foreground = s.cell(0, 0).unwrap().style();
        assert_eq!(foreground.fg, Color::Rgb(10, 20, 30));
        assert_eq!(foreground.bg, Color::Default);

        let background = s.cell(0, 1).unwrap().style();
        assert_eq!(background.fg, Color::Rgb(10, 20, 30));
        assert_eq!(background.bg, Color::Indexed(196));
    }

    #[test]
    fn attributes_survive_the_geometry_the_shadow_must_track() {
        // Erase fills cells with the current attributes, scrolling moves
        // rows, and the alternate screen swaps grids. The shadow follows the
        // same byte stream, so all three must line up — the snapshot's
        // debug assertion checks the grids match on every call here.
        let emu = emu_with(b"\x1b[8mmasked\r\nrow2\r\nrow3\r\nrow4\r\nrow5");
        let s = emu.snapshot();
        // "masked" scrolled off; every remaining cell is still concealed.
        assert!(s.cell(0, 0).unwrap().style().conceal, "{s}");
        assert!(s.cell(3, 0).unwrap().style().conceal, "{s}");

        let emu = emu_with(b"\x1b[9mstruck\x1b[?1049hALT");
        let s = emu.snapshot();
        assert!(s.cell(0, 6).unwrap().style().strikethrough, "{s}");
    }

    /// `stream` on a `rows` x `cols` screen, fed whole and a character at a
    /// time, as the `styles:` block of the text format, which names the
    /// grid's attributes and the shadow's (blink, conceal, strikethrough)
    /// alike. The two feeds must agree on everything a snapshot shows.
    fn styles_of(rows: u16, cols: u16, stream: &str) -> String {
        let (whole, bytewise) = whole_and_bytewise(rows, cols, 0, stream.as_bytes());
        assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
        let text = whole.snapshot().with_styles().to_string();
        text.split("\n\nstyles:\n").nth(1).unwrap().to_owned()
    }

    /// An erase gives the cells it clears the colours in force and nothing
    /// else, as xterm's `ClearCells` does (`TERM_COLOR_FLAGS`, screen.c
    /// 863), in the grid and in the shadow alike: #817's table, then the
    /// selective forms, an erase at a pending wrap, and the attributes
    /// back in force for what is drawn after.
    #[test]
    fn an_erase_keeps_only_the_colours_in_force() {
        for (rows, stream, styles) in [
            (2, "\x1b[7m title \x1b[K", "0: 0-6 reverse"),
            (3, "top\r\n\x1b[1;3;4;5;8m\x1b[J", "(none)"),
            (2, "abcdef\r\x1b[9;44m\x1b[3X", "0: 0-2 bg=4"),
            (2, "abcdef\x1b[4m\x1b[1K", "(none)"),
            (2, "\x1b[7m title \x1b[?K", "0: 0-6 reverse"),
            (3, "top\r\n\x1b[5;8m\x1b[?2J", "(none)"),
            (2, "\x1b[2;41mab\x1b[2K", "0: 0-11 bg=1"),
            (2, "\x1b[1;32mab\x1b[K", "0: 0-1 fg=2 bold; 2-11 fg=2"),
            (
                2,
                "\x1b[7;9mtwelve chars\x1b[K",
                "0: 0-10 reverse strikethrough",
            ),
            (2, "\x1b[7;5m ab\x1b[Kcd", "0: 0-4 blink reverse"),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(rows, 12, &stream), styles, "{stream:?}");
        }
    }

    /// An erase that starts or ends in the middle of a wide character
    /// clears the half it does not reach too, in the colours in force, as
    /// xterm's `ClearRight` and `ClearLeft` do (`DamagedCurCells` and
    /// `ClearInLine2`, util.c). vt100 blanked that half in the character's
    /// own attributes, or in the default ones, and the erase's second pass
    /// put it right in neither (#930). On a row of four wide characters in
    /// reverse, one case per row of the issue's table, then the private
    /// forms, more than colours in force, and carriers of the shadow's.
    #[test]
    fn an_erase_that_splits_a_wide_character_clears_both_halves() {
        const ROW: &str = "\x1b[7m\u{6771}\u{6771}\u{6771}\u{6771}\x1b[0m\x1b[44m";
        for (erase, styles, col) in [
            ("\x1b[2G\x1b[X", "0: 0-1 bg=4; 2-7 reverse", 1),
            ("\x1b[H\x1b[X", "0: 0-1 bg=4; 2-7 reverse", 0),
            ("\x1b[2G\x1b[2X", "0: 0-3 bg=4; 4-7 reverse", 1),
            ("\x1b[2G\x1b[4X", "0: 0-5 bg=4; 6-7 reverse", 1),
            ("\x1b[2G\x1b[99X", "0: 0-7 bg=4", 1),
            ("\x1b[2G\x1b[K", "0: 0-7 bg=4", 1),
            ("\x1b[2G\x1b[J", "0: 0-7 bg=4\n1: 0-7 bg=4", 1),
            ("\x1b[3G\x1b[1K", "0: 0-3 bg=4; 4-7 reverse", 2),
            ("\x1b[3G\x1b[1J", "0: 0-3 bg=4; 4-7 reverse", 2),
            ("\x1b[8G\x1b[X", "0: 0-5 reverse; 6-7 bg=4", 7),
            ("\x1b[X", "0: 0-5 reverse; 6-7 bg=4", 7),
            ("\x1b[K", "0: 0-5 reverse; 6-7 bg=4", 7),
            ("\x1b[2G\x1b[?K", "0: 0-7 bg=4", 1),
            ("\x1b[2G\x1b[?J", "0: 0-7 bg=4\n1: 0-7 bg=4", 1),
            ("\x1b[3G\x1b[?1K", "0: 0-3 bg=4; 4-7 reverse", 2),
            ("\x1b[3G\x1b[?1J", "0: 0-3 bg=4; 4-7 reverse", 2),
            // The colours alone, whatever else is in force.
            ("\x1b[7;1;5;9m\x1b[2G\x1b[2X", "0: 0-3 bg=4; 4-7 reverse", 1),
            // Whole characters are cleared as before.
            ("\x1b[3G\x1b[2X", "0: 0-1 reverse; 2-3 bg=4; 4-7 reverse", 2),
            ("\x1b[4G\x1b[1K", "0: 0-3 bg=4; 4-7 reverse", 3),
        ] {
            let stream = format!("{ROW}{erase}\x1b[0m");
            assert_eq!(styles_of(2, 8, &stream), styles, "{erase:?}");
            let s = emu_with_size(2, 8, stream.as_bytes()).snapshot();
            assert_eq!(s.cursor(), (0, col, true), "{erase:?}: {s}");
        }
        assert_eq!(
            styles_of(2, 8, "\x1b[5;9m\u{6771}\u{6771}\x1b[0m\x1b[2G\x1b[2X"),
            "(none)"
        );
        // Nothing beside the character is touched.
        let s = emu_with_size(2, 8, "a\u{6771}b\u{6771}c\x1b[3G\x1b[3X".as_bytes()).snapshot();
        assert_eq!(s.text(), "a     c\n", "{s}");
    }

    /// `REP` with a control inside it, which moves the cursor in passing,
    /// may draw on the second half of a wide character, and then erases
    /// the character first, as any character drawn there does (#930). A
    /// repeat that wraps instead leaves it (#911).
    #[test]
    fn a_repeat_drawn_on_a_second_half_erases_the_wide_character() {
        let stream = "\x1b[7m\u{6771}\x1b[0m\x1b[3GX\x1b[\x08\x08b";
        assert_eq!(styles_of(2, 8, stream), "(none)");
        let s = emu_with_size(2, 8, stream.as_bytes()).snapshot();
        assert_eq!(s.text(), " XX\n", "{s}");
        // A tab inside it puts the cursor on the last column: a wide
        // character does not fit there, and a narrow one is drawn.
        for (stream, text) in [
            (
                "abcdef\u{6771}\r\u{4eac}\x1b[\tb",
                "\u{4eac}cdef\u{6771}\n\u{4eac}",
            ),
            ("abcdef\u{6771}\rx\x1b[\tb", "xbcdef x\n"),
        ] {
            let s = emu_with_size(2, 8, stream.as_bytes()).snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
        }
    }

    /// What a scroll, `IL`, `DL`, `ICH`, `DCH`, `SU` or `SD` brings in is
    /// filled with the colours in force, as xterm fills it (BCE, the `bce`
    /// that `xterm-256color` declares): #818's table on an 8x3 screen,
    /// then the same inside a region and under origin mode, `IND`, `NEL`,
    /// a scroll from a pending wrap, a foreground colour alone, and the
    /// attributes left in force for what is drawn after, in both parsers.
    #[test]
    fn what_a_scroll_or_an_insert_brings_in_takes_the_colours_in_force() {
        for (stream, styles) in [
            ("a\r\nb\r\nc\x1b[44m\r\nd", "2: 0-7 bg=4"),
            ("a\r\nb\x1b[H\x1b[44m\x1bM", "0: 0-7 bg=4"),
            ("a\r\nb\x1b[44m\x1b[S", "2: 0-7 bg=4"),
            ("a\r\nb\x1b[H\x1b[44m\x1b[L", "0: 0-7 bg=4"),
            ("a\r\nb\x1b[H\x1b[44m\x1b[M", "2: 0-7 bg=4"),
            ("abcdef\r\x1b[44m\x1b[2@", "0: 0-1 bg=4"),
            ("abcdef\r\x1b[44m\x1b[2P", "0: 6-7 bg=4"),
            // From a pending wrap and on a wide character's second half,
            // where the edit is carried out from the last column and the
            // character erased first (#814, #822), in the colours alone.
            ("abcdefgh\x1b[44m\x1b[2@", "0: 7 bg=4"),
            ("abcdefgh\x1b[44m\x1b[2P", "0: 7 bg=4"),
            ("\u{6f22}x\x1b[2G\x1b[7;44m\x1b[@", "0: 0-2 bg=4"),
            // Above the region `RI` moves the cursor and scrolls nothing.
            ("\x1b[2;3r\x1b[H\x1b[44m\x1bM", "(none)"),
            // The rest of #818's sequences, and the counts.
            ("a\x1b[44m\x1b[2T", "0: 0-7 bg=4\n1: 0-7 bg=4"),
            ("a\x1b[44m\x1b[9S", "0: 0-7 bg=4\n1: 0-7 bg=4\n2: 0-7 bg=4"),
            (
                "\x1b[2;3r\x1b[2H\x1b[44m\x1b[5L",
                "1: 0-7 bg=4\n2: 0-7 bg=4",
            ),
            ("\x1b[1;2r\x1b[3H\x1b[44m\x1b[L", "(none)"),
            ("\x1b[2;3r\x1b[?6h\x1b[2H\x1b[44m\n", "2: 0-7 bg=4"),
            ("\x1b[2;3r\x1b[?6h\x1b[44m\x1bM", "1: 0-7 bg=4"),
            ("a\r\nb\r\nc\x1b[44m\x1bD", "2: 0-7 bg=4"),
            ("a\r\nb\r\nc\x1b[44m\x1bEd", "2: 0-7 bg=4"),
            ("a\r\nb\r\nc\x1b[32m\x0b", "2: 0-7 fg=2"),
            ("a\r\nb\r\nc\x1b[32m\x0cd", "2: 0-7 fg=2"),
            ("\x1b[3Habcdefgh\x1b[44m\n", "2: 0-7 bg=4"),
            (
                "a\r\nb\r\nc\x1b[1;5;44m\r\nd",
                "2: 0 bg=4 bold blink; 1-7 bg=4",
            ),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(3, 8, &stream), styles, "{stream:?}");
        }
        // A line feed reads the grid's colours only after an escape or with
        // a colour in force; a read that ends inside the SGR leaves the
        // next one to end it with no ESC of its own. Cut in two everywhere.
        let stream = b"a\r\nb\r\nc\r\nd\x1b[44m\r\ne\x1b[0m\r\nf";
        let whole = emu_fed_in_pieces(stream, &[]);
        for cut in 1..stream.len() {
            let cut_emu = emu_fed_in_pieces(stream, &[cut]);
            assert_eq!(observed(&cut_emu), observed(&whole), "cut at {cut}");
        }
        let text = whole.snapshot().with_styles().to_string();
        assert!(text.ends_with("styles:\n2: 0-9 bg=4"), "{text}");
    }

    /// `CSI T` is `SD` only with one parameter, and not 0: xterm takes
    /// `CSI 0 T` and `CSI T` with more than one parameter for mouse
    /// highlight tracking (`CASE_TRACK_MOUSE`, charproc.c 4030-4053), which
    /// draws nothing without a highlight-tracking press to answer. vt100
    /// scrolled the region down for every one, reading the 0 as 1, and the
    /// rows it brought in took the colours in force. Nothing is listed
    /// either, since xterm ignores them as termlens now does.
    #[test]
    fn csi_t_with_a_zero_or_more_than_one_parameter_scrolls_nothing() {
        for (written, text) in [
            ("\x1b[0T", "1\n2\n3"),
            ("\x1b[00T", "1\n2\n3"),
            ("\x1b[1;2T", "1\n2\n3"),
            ("\x1b[;T", "1\n2\n3"),
            ("\x1b[2;T", "1\n2\n3"),
            ("\x1b[0;1;1;1;3T", "1\n2\n3"),
            ("\x1b[44m\x1b[0T\x1b[0m", "1\n2\n3"),
            // `SD` itself, by its one parameter, an omitted one as 1.
            ("\x1b[T", "\n1\n2"),
            ("\x1b[1T", "\n1\n2"),
            ("\x1b[2T", "\n\n1"),
        ] {
            let stream = format!("1\r\n2\r\n3\x1b[H{written}");
            let (whole, bytewise) = whole_and_bytewise(3, 4, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{written:?}");
            let screen = whole.snapshot();
            assert_eq!(screen.text(), text, "{written:?}");
            assert_eq!(screen.cursor(), (0, 0, true), "{written:?}");
            assert!(screen.unsupported().is_empty(), "{written:?}");
            let styled = screen.with_styles().to_string();
            assert!(styled.ends_with("styles:\n(none)"), "{written:?}: {styled}");
        }
    }

    /// A cursor save keeps the rendition per screen, as xterm keeps a save
    /// per screen (`screen->sc[screen->whichBuf]`): #819's table, in the
    /// grid and in the shadow (blink, strikethrough), whole and bytewise,
    /// then a reset that forgets both saves and a `1049` in a mode list.
    #[test]
    fn a_cursor_save_keeps_its_rendition_per_screen() {
        for (stream, styles) in [
            ("A\x1b[?1049h\x1b[31;5mB\x1b7\x1b[0m\x1b[?1049lC", "(none)"),
            (
                "\x1b[1m\x1b7\x1b[0mA\x1b[?47h\x1b[4;9m\x1b7\x1b[0m\x1b[?47l\x1b8C",
                "0: 0 bold",
            ),
            (
                "\x1b[1m\x1b7\x1b[0mA\x1b[?47h\x1b[!p\x1b[?47l\x1b8C",
                "0: 0 bold",
            ),
            // The alternate screen's own save comes back on it.
            (
                "\x1b[?47h\x1b[5;31m\x1b7\x1b[0m\x1b[?47l\x1b[1m\x1b7\x1b[?47h\x1b8C",
                "0: 0 fg=1 blink",
            ),
            // A reset forgets both screens' saves.
            ("\x1b[1;9m\x1b7\x1bc\x1b8C", "(none)"),
            ("\x1b[?47h\x1b[1m\x1b7\x1bc\x1b[?47h\x1b8C", "(none)"),
            // 1049 named beside other modes.
            (
                "\x1b[4m\x1b[?25;1049h\x1b[0;7m\x1b7\x1b[?1049;25lC",
                "0: 0 underline",
            ),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(3, 12, &stream), styles, "{stream:?}");
        }
        // The alternate screen's saved position survives a `1049` round
        // trip, which vt100 clears it in (#819's last row), and a `1049 h`
        // written on the alternate screen saves there, as xterm's does.
        for (stream, at) in [
            (
                "\x1b[?1049h\x1b[3;3H\x1b7\x1b[?1049l\x1b[?1049h\x1b8X",
                (2, 2),
            ),
            (
                "\x1b[?1049h\x1b[2;3H\x1b7\x1b[4;2H\x1b[?1049h\x1b8X",
                (3, 1),
            ),
            ("\x1b[?1049h\x1b[?1049l\x1b[?1049h\x1b8X", (0, 0)),
            // The save keeps the origin mode it was made under, as xterm's
            // `CursorSave` keeps `ORIGIN` in `sc[1]`: restored, the region
            // set next homes the cursor to its top.
            ("\x1b[?6h\x1b[?1049h\x1b[?1049h\x1b8\x1b[2;3rX", (1, 0)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 12, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            assert_eq!(whole.snapshot().find("X"), Some(at), "{stream:?}");
        }
        // A save at a pending wrap comes back pending over the cleared
        // screen's blank last column: the next character wraps and, on
        // the bottom row, scrolls `top` away, as in xterm.
        let stream = b"\x1b[?1049h\x1b[4Habcdefgh\x1b7\x1b[?1049l\x1b[?1049htop\x1b8X";
        let (whole, bytewise) = whole_and_bytewise(4, 8, 0, stream);
        assert_eq!(observed(&whole), observed(&bytewise));
        assert_eq!(whole.snapshot().text(), "\n\n\nX");
    }

    /// The pieces [`random_attribute_streams_read_the_same_whole_and_bytewise`]
    /// builds its streams from: text, controls, SGRs that set colours and
    /// attributes of both parsers, and the sequences #817 to #819 settle.
    const ATTRIBUTE_PIECES: &[&str] = &[
        "ab",
        "xyz",
        "東",
        "\r",
        "\n",
        "\r\n",
        "\x1b[H",
        "\x1b[3;5H",
        "\x1b[9G",
        "\x1b[0m",
        "\x1b[1m",
        "\x1b[4;5m",
        "\x1b[7m",
        "\x1b[8;9m",
        "\x1b[41m",
        "\x1b[32;44m",
        "\x1b[38;5;200m",
        "\x1b[K",
        "\x1b[1K",
        "\x1b[2K",
        "\x1b[J",
        "\x1b[1J",
        "\x1b[2J",
        "\x1b[2X",
        "\x1b[X",
        "\x1b[?K",
        "\x1b[?1J",
        "\x1b[L",
        "\x1b[2M",
        "\x1b[3@",
        "\x1b[P",
        "\x1b[S",
        "\x1b[2T",
        "\x1bM",
        "\x1bD",
        "\x1bE",
        "\x0b",
        "\x0c",
        "\x1b[2;3r",
        "\x1b[r",
        "\x1b[?6h",
        "\x1b[?6l",
        "\n\n\n",
        "\x1b7",
        "\x1b8",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[?47h",
        "\x1b[?47l",
        "\x1b[!p",
        "\x1bc",
        "\x1b[?1049;6h",
        "\x08",
        "\x1b[2A",
        "\x1b[3d",
        "abcdefgh",
    ];

    /// A bounded random check of the attribute fixes: a few thousand short
    /// streams of [`ATTRIBUTE_PIECES`], each fed whole and a character at a
    /// time, must read the same, and the snapshot's own check holds the
    /// shadow's grid to the primary's. Ignored for its run time; run it
    /// with `--ignored` after a change to how either parser is fed.
    #[test]
    #[ignore = "a bounded random search, run by hand"]
    fn random_attribute_streams_read_the_same_whole_and_bytewise() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below as u64).unwrap()
        };
        for _ in 0..4000 {
            let len = 1 + next(14);
            let stream: String = (0..len)
                .map(|_| ATTRIBUTE_PIECES[next(ATTRIBUTE_PIECES.len())])
                .collect();
            for (rows, cols, scrollback) in [(4, 8, 0), (3, 6, 4)] {
                let (whole, bytewise) =
                    whole_and_bytewise(rows, cols, scrollback, stream.as_bytes());
                assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            }
        }
    }

    /// A 96-character or a `%` designation replaces the set in force, as
    /// xterm's does, and is not listed: both rows of #824's table draw
    /// `─q`, whole and split at every byte.
    #[test]
    fn a_96_character_or_percent_designation_ends_line_drawing() {
        for stream in ["\x1b(0q\x1b(%5q\x1b(B", "\x1b)0\x0eq\x1b-Aq\x0f"] {
            let (whole, bytewise) = whole_and_bytewise(2, 10, 0, stream.as_bytes());
            for emu in [whole, bytewise] {
                let s = emu.snapshot();
                assert_eq!(s.row_text(0).trim_end(), "\u{2500}q", "{stream:?}");
                assert!(
                    s.unsupported().is_empty(),
                    "{stream:?}: {:?}",
                    s.unsupported()
                );
            }
        }
    }

    /// `ESC ( 0 l q q q k` is a box. Both parsers receive the translated
    /// stream — the snapshot's correspondence check would fail otherwise.
    #[test]
    fn dec_special_graphics_reaches_the_grid_as_the_glyphs_it_draws() {
        let emu = emu_with(b"\x1b(0lqqqk\x1b(B\r\nplain");
        let s = emu.snapshot();
        assert_eq!(
            s.text(),
            "\u{250c}\u{2500}\u{2500}\u{2500}\u{2510}\nplain\n\n"
        );
        assert_eq!(s.find("\u{2510}"), Some((0, 4)), "one cell per glyph");
        assert!(!s.contains("lqqqk"));

        // SO/SI with the set in G1, the vt100-terminfo shape.
        let emu = emu_with(b"\x1b)0\x0elqk\x0f ok");
        assert_eq!(
            emu.snapshot().row_text(0).trim_end(),
            "\u{250c}\u{2500}\u{2510} ok"
        );

        // G2 + SS2 and G3 + SS3: one graphic, then the locked set resumes.
        // `|` is itself a Special Graphics byte, so a stuck shift is `≠`.
        let emu = emu_with(b"\x1b*0\x1bNl\x1b(B|");
        assert_eq!(emu.snapshot().row_text(0).trim_end(), "\u{250c}|");
        let emu = emu_with(b"\x1b+0\x1bOl\x1b(B|");
        assert_eq!(emu.snapshot().row_text(0).trim_end(), "\u{250c}|");
    }

    /// A style set inside the graphics set travels with the glyph, and the
    /// attribute shadow stays in step: the rewrite happens before either
    /// parser, so the two grids are still the same shape.
    #[test]
    fn a_styled_line_drawing_run_keeps_its_style_and_the_shadow_in_step() {
        let emu = emu_with(b"\x1b(0\x1b[31;9mqq\x1b[0m\x1b(Bq");
        let s = emu.snapshot();
        assert_eq!(s.row_text(0).trim_end(), "\u{2500}\u{2500}q");
        let drawn = *s.cell(0, 0).unwrap().style();
        assert_eq!(drawn.fg, Color::Indexed(1));
        assert!(drawn.strikethrough, "the shadow-carried attribute too");
        assert_eq!(s.cell(0, 2).unwrap().style(), &Style::default());
    }

    /// A translated byte that also closes a frame, split across feeds: the
    /// staged glyph must reach the grid before the stop is reported, and a
    /// designation split across chunks must still apply.
    #[test]
    fn translation_survives_chunk_boundaries_and_frame_stops() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"\x1b(");
        feed_all(&mut emu, b"0\x1b[?2026hl");
        feed_all(&mut emu, b"q\x1b[?2026lk");
        let s = emu.snapshot();
        assert_eq!(s.row_text(0).trim_end(), "\u{250c}\u{2500}\u{2510}");
        assert!(!emu.in_sync_update());
    }

    #[test]
    fn hidden_cursor_is_reported() {
        let emu = emu_with(b"\x1b[?25l");
        assert_eq!(emu.snapshot().cursor(), (0, 0, false));
    }

    #[test]
    fn a_pending_wrap_cursor_stays_inside_the_grid_and_round_trips() {
        let mut emu = Vt100Emulator::new(3, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"0123456789");
        let screen = emu.snapshot();
        assert_eq!(screen.cursor(), (0, 9, true));
        let saved = screen.to_string();
        assert_eq!(
            Screen::parse(&saved)
                .expect("saved screen round-trips")
                .to_string(),
            saved
        );
    }

    #[test]
    fn mid_sequence_tracks_partial_escape() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"text\x1b[3");
        assert!(emu.mid_sequence());
        feed_all(&mut emu, b"1m");
        assert!(!emu.mid_sequence());
    }

    /// At the Begin with the screen a terminal goes on showing until the
    /// End, and at the End with the complete frame, whatever follows either
    /// in the same read.
    #[test]
    fn process_stops_at_both_ends_of_a_synchronized_update() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        let stream = b"old\r\x1b[?2026hframe1\x1b[?2026lnext";

        let begun = emu.process(stream);
        assert_eq!(begun.stop, Some(Stop::UpdateBegun));
        assert_eq!(&stream[..begun.consumed], b"old\r\x1b[?2026h" as &[u8]);
        assert_eq!(emu.snapshot().text(), "old\n\n\n");
        assert!(emu.in_sync_update());

        let rest = &stream[begun.consumed..];
        assert!(emu.update_ends_in(rest));
        let ended = emu.process(rest);
        assert!(
            matches!(ended.stop, Some(Stop::FrameComplete(_))),
            "stop: {:?}",
            ended.stop
        );
        // Everything through the ESU is consumed; "next" is not.
        assert_eq!(&rest[..ended.consumed], b"frame1\x1b[?2026l" as &[u8]);
        // The screen at the stop is the complete frame, untouched by "next".
        assert_eq!(emu.snapshot().text(), "frame1\n\n\n");
        assert!(!emu.in_sync_update());

        let rest = &rest[ended.consumed..];
        assert!(!emu.update_ends_in(rest), "no update is open");
        assert!(emu.process(rest).stop.is_none());
        assert!(emu.snapshot().contains("frame1next"));
    }

    /// The sequence a stream ends in is known, if nobody carried it out, as
    /// the record lists it, whatever came before it in the same feed, and
    /// however the stream was split (#993). One that something came after, a
    /// question termlens knows, and one that it carried out are none.
    #[test]
    fn a_stream_that_ends_in_a_sequence_nobody_carried_out_names_it() {
        for (stream, want) in [
            // What the issue tried, and other questions of xterm, kitty and
            // iTerm2 that termlens has no table for.
            ("\x1b[?4m", Some("^[[?4m")),
            ("\x1b[x", Some("^[[x")),
            // The record leaves a lone zero out.
            ("\x1b[0x", Some("^[[x")),
            ("\x1b[1$w", Some("^[[1$w")),
            ("\x1b[&u", Some("^[[&u")),
            ("\x05", Some("^E")),
            ("\x1b]21;foreground=?\x07", Some("^[]21;foreground=?")),
            ("\x1b]21;foreground=?\x1b\\", Some("^[]21;foreground=?")),
            (
                "\x1b]1337;ReportCellSize\x07",
                Some("^[]1337;ReportCellSize"),
            ),
            ("\x1bP?z\x1b\\", Some("^[P?z")),
            ("\x1b_question\x1b\\", Some("^[_question")),
            // With something before it, listed already, or after a colour
            // that the emulator rewrites.
            ("ab \x1b[?4m", Some("^[[?4m")),
            ("\x1b[?4mab\x1b[?4m", Some("^[[?4m")),
            ("\x1b[x\x1b[?4m", Some("^[[?4m")),
            ("\x1b[38;5;3m\x1b[?4m", Some("^[[?4m")),
            ("\x1b[58;5;3m", Some("^[[58;5;3m")),
            // Something came after it, if only the start of a sequence.
            ("\x1b[?4ma", None),
            ("\x1b[?4m\r", None),
            ("\x1b[?4m\x1b[H", None),
            ("\x1b[?4m\x1b", None),
            ("\x1b[?4m\x1b[", None),
            ("\x1b_question\x1b\\a", None),
            ("\x1b]21;foreground=?\x07\x1b]0;title\x07", None),
            // A question termlens answers or names, and what it carries out.
            ("\x1b[6n", None),
            ("\x1b[>q", None),
            ("\x1b[?4m\x1b[>q", None),
            ("\x1b[1m", None),
            ("\x1b[3b", None),
            ("\x1b]0;title\x07", None),
            ("ab", None),
            ("", None),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 20, 2, stream.as_bytes());
            assert_eq!(whole.ends_unheeded(), want, "{stream:?}");
            assert_eq!(bytewise.ends_unheeded(), want, "{stream:?}, by bytes");
        }
    }

    /// A Begin inside an open update neither restarts the frame's clock nor
    /// its count: the span is the application's from its first Begin to
    /// the End, as kitty takes the second for a no-op (#838). Fed whole and
    /// a byte at a time, so the stamp cannot depend on where a read split.
    #[test]
    fn a_second_begin_inside_an_open_update_keeps_the_frame_s_span() {
        let gap = Duration::from_millis(40);
        for bytewise in [false, true] {
            let mut emu = Vt100Emulator::new(4, 20, 0, crate::graphics::DEFAULT_CAPTURE, false);
            let mut span = None;
            let mut run = |emu: &mut Vt100Emulator, bytes: &[u8]| {
                let pieces: Vec<&[u8]> = if bytewise {
                    bytes.chunks(1).collect()
                } else {
                    vec![bytes]
                };
                for piece in pieces {
                    let mut off = 0;
                    while off < piece.len() {
                        let done = emu.process(&piece[off..]);
                        off += done.consumed;
                        if let Some(Stop::FrameComplete(frame)) = done.stop {
                            span = Some(frame);
                        }
                    }
                }
            };
            run(&mut emu, b"\x1b[?2026hAAAAAAAAAA");
            std::thread::sleep(gap);
            run(&mut emu, b"\x1b[?2026hBB\x1b[?2026l");
            let span = span.expect("the End closes the frame");
            assert!(span.duration >= gap, "bytewise {bytewise}: {span:?}");
            assert_eq!(span.printable, 12, "bytewise {bytewise}");
            assert!(emu.snapshot().contains("AAAAAAAAAABB"));
        }
    }

    /// A mode list naming `2026` and a switch of screens opens or closes
    /// the update and switches too: the End in `CSI ? 2026 ; 1049 l` stops
    /// `process` after the list, on the main screen with the cursor the set
    /// saved. Both took the update alone, and the switch was left to
    /// vt100, which did not carry the cursor or the region (#820).
    #[test]
    fn a_list_naming_2026_and_a_switch_does_both() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        let (open, close) = (
            b"ab\r\nabc\x1b[?1049;2026hX" as &[u8],
            b"\x1b[?2026;1049lnext" as &[u8],
        );
        feed_all(&mut emu, open);
        assert!(emu.in_sync_update());
        assert_eq!(emu.snapshot().find("X"), Some((1, 3)));
        let done = emu.process(close);
        assert!(
            matches!(done.stop, Some(Stop::FrameComplete(_))),
            "stop: {:?}",
            done.stop
        );
        assert_eq!(&close[..done.consumed], b"\x1b[?2026;1049l" as &[u8]);
        assert!(!emu.in_sync_update());
        let s = emu.snapshot();
        assert_eq!(s.text(), "ab\nabc\n\n");
        assert_eq!(s.cursor(), (1, 3, true));
    }

    #[test]
    fn in_sync_update_is_true_between_bsu_and_esu() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"\x1b[?2026hpartial");
        assert!(emu.in_sync_update());
        assert!(!emu.mid_sequence()); // the escape itself is finished
        feed_all(&mut emu, b"\x1b[?2026l");
        assert!(!emu.in_sync_update());
    }

    /// urxvt mouse mode is honoured, so DECRQM can answer for it, and the
    /// encodings vt100 does know are answered from the same record: after
    /// `?1006h ?1015h ?1015l` xterm is back on the legacy form, where vt100
    /// alone still said SGR (#640).
    #[test]
    fn the_urxvt_mouse_encoding_is_tracked_and_reported() {
        let emu = emu_with(b"\x1b[?1000h\x1b[?1015h");
        assert_eq!(emu.input_modes().mouse_encoding, MouseEncoding::Urxvt);
        assert_eq!(emu.mode_state(1015), ModeState::Set);
        assert_eq!(emu.mode_state(1006), ModeState::Reset);

        let emu = emu_with(b"\x1b[?1006h\x1b[?1015h\x1b[?1015l");
        assert_eq!(emu.input_modes().mouse_encoding, MouseEncoding::Legacy);
        assert_eq!(emu.mode_state(1015), ModeState::Reset);
        assert_eq!(emu.mode_state(1006), ModeState::Reset);
    }

    /// After RIS, DECRQM, the input path and the frame clock all agree that
    /// focus reporting is off and no update is open (#623).
    #[test]
    fn a_hard_reset_reports_focus_and_synchronized_output_reset() {
        let mut emu = emu_with(b"\x1b[?1004h\x1b[?2026hhalf");
        assert_eq!(emu.mode_state(1004), ModeState::Set);
        assert_eq!(emu.mode_state(2026), ModeState::Set);
        feed_all(&mut emu, b"\x1bcREADY");
        assert_eq!(emu.mode_state(1004), ModeState::Reset);
        assert_eq!(emu.mode_state(2026), ModeState::Reset);
        assert!(!emu.input_modes().focus_events);
        assert!(!emu.in_sync_update());
        assert!(
            emu.frame_started.is_none(),
            "the half-drawn frame is dropped"
        );
        assert_eq!(emu.snapshot().row_text(0).trim_end(), "READY");
    }

    /// The grid and the tracker stay in step across a control inside an
    /// escape (#627). The CR runs and the escape goes on, so the first `q`
    /// ends it and the rest draw in the designated line art; before, the
    /// tracker staged them as UTF-8 that vte swallowed inside the escape,
    /// and the screen came out blank. And the query after a BEL there is
    /// one the grid's parser runs, so it must be one the responder sees.
    #[test]
    fn a_control_inside_an_escape_keeps_the_grid_and_the_tracker_in_step() {
        let emu = emu_with(b"\x1b(0\x1b\rqqqq\r\nxx");
        assert_eq!(
            emu.snapshot().text(),
            "\u{2500}\u{2500}\u{2500}\n\u{2502}\u{2502}\n\n"
        );

        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        let processed = emu.process(b"\x1b\x07[6nafter");
        assert_eq!(
            processed.stop,
            Some(Stop::Query(super::super::Query::CursorPosition {
                private: false
            }))
        );
        feed_all(&mut emu, &b"\x1b\x07[6nafter"[processed.consumed..]);
        let s = emu.snapshot();
        assert_eq!(s.bells(), 1);
        assert_eq!(s.row_text(0).trim_end(), "after");
    }

    /// A character above U+00FF inside an escape ends it, and neither the
    /// escape nor the character does anything (#931): xterm's parse tables
    /// end at 255, and `doparsing` (charproc.c 3225) goes back to ground at
    /// a character past them. termlens took the next letter for the final
    /// byte: `CSI 1`, `…`, `done` moved the cursor and printed `one`.
    #[test]
    fn a_character_above_latin_1_ends_the_escape_it_stands_in() {
        for (bytes, row) in [
            ("\x1b[38;5\u{2026}abc", "abc"),
            ("\x1b[1\u{2026}done", "done"),
            ("\x1b\u{2026}abc", "abc"),
            ("\x1b[\u{2026}abc", "abc"),
            ("\x1b(\u{2026}0q", "0q"),
            ("\x1b[?25\u{2026}lx", "lx"),
            ("\x1b[1 \u{2026}qx", "qx"),
            // In the state vte ignores the rest of a CSI in.
            ("\x1b[1$2\u{2026}abc", "abc"),
            // Wide, past the BMP, and what an invalid byte is read as.
            ("\x1b[1\u{6771}abc", "abc"),
            ("\x1b[1\u{1f600}abc", "abc"),
            ("\x1b[1\u{fffd}abc", "abc"),
            // A formatting character takes no column and ends it too.
            ("\x1b[1\u{200b}abc", "abc"),
            // The escape's `ESC` still ends the string before it.
            ("\x1b]0;t\x1b\u{2026}abc", "abc"),
        ] {
            let (whole, split) = whole_and_bytewise(4, 10, 0, bytes.as_bytes());
            for emu in [&whole, &split] {
                let s = emu.snapshot();
                assert_eq!(s.row_text(0).trim_end(), row, "{bytes:?}");
                let after = u16::try_from(row.len()).unwrap();
                assert_eq!(s.cursor(), (0, after, true), "{bytes:?}");
                assert!(s.unsupported().is_empty(), "{bytes:?}");
            }
        }

        // The question is never asked, and the next escape is read whole.
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        let bytes = "\x1b[6\u{2026}n\x1b[31mx".as_bytes();
        assert_eq!(emu.process(bytes).stop, None);
        let s = emu.snapshot();
        assert_eq!(s.row_text(0).trim_end(), "nx");
        assert_eq!(s.cell(0, 1).unwrap().style().fg, Color::Indexed(1));
    }

    /// What does not end one: a character up to U+00FF, which vte ignores
    /// there, and a combining mark, which xterm adds to the character before
    /// the escape without its parser seeing it (charproc.c 3099). Inside a
    /// string any character is the string's own.
    #[test]
    fn a_latin_1_character_or_a_combining_mark_leaves_the_escape_open() {
        for bytes in ["\x1b[3\u{e9}1mab", "\x1b[3\u{85}1mab", "\x1b[3\u{301}1mab"] {
            let (whole, split) = whole_and_bytewise(4, 10, 0, bytes.as_bytes());
            for emu in [&whole, &split] {
                let s = emu.snapshot();
                assert_eq!(s.row_text(0).trim_end(), "ab", "{bytes:?}");
                let red = Color::Indexed(1);
                assert_eq!(s.cell(0, 0).unwrap().style().fg, red, "{bytes:?}");
            }
        }
        let title = "\x1b]0;disk\u{2026}\x07x\x1b_\u{2026}y\x1b\\z";
        let (whole, split) = whole_and_bytewise(4, 10, 0, title.as_bytes());
        for emu in [&whole, &split] {
            let s = emu.snapshot();
            assert_eq!(s.title(), "disk\u{2026}");
            assert_eq!(s.row_text(0).trim_end(), "xz");
        }
    }

    /// A C0 control inside an SGR is executed and the SGR goes on, as vte
    /// and xterm read it, so the screen is the one the control gives
    /// written just ahead of the sequence: the cell gets exactly the SGR's
    /// attributes. The shadow took the primary's attributes for its
    /// carriers there — `ESC[3` BEL `m` was italic and concealed, `ESC[8`
    /// BEL `m` concealed nothing — and `ESC[58;5;1` BEL `m` was bold and
    /// blinking, #579 again (#755). The control may come right after the
    /// ESC, after an open `OSC` that ESC ends, or in a CSI held short.
    /// Whole, split once at every character, and a character at a time.
    #[test]
    fn a_control_inside_an_sgr_is_executed_and_the_sgr_applies() {
        let long = format!("\x1b[{}8\x07m", "0".repeat(300));
        let cases: &[(&str, &str, &str)] = &[
            ("ab", "\x1b[3\x07m", "\x07\x1b[3m"),
            ("ab", "\x1b[1\x07m", "\x07\x1b[1m"),
            ("ab", "\x1b[4\x07m", "\x07\x1b[4m"),
            ("ab", "\x1b[8\x07m", "\x07\x1b[8m"),
            ("ab", "\x1b[9\x07m", "\x07\x1b[9m"),
            ("ab", "\x1b[5\x07m", "\x07\x1b[5m"),
            ("ab", "\x1b[3\rm", "\r\x1b[3m"),
            ("ab", "\x1b[8\x08m", "\x08\x1b[8m"),
            ("ab", "\x1b[3;\x7f5m", "\x1b[3;5m"),
            ("ab", "\x1b\x07[8m", "\x07\x1b[8m"),
            ("ab", "\x1b[\u{e9}9m", "\x1b[9m"),
            ("ab", "\x1b[58;5;1\x07m", "\x07\x1b[58;5;1m"),
            ("ab", "\x1b[38:2::1:2:3\x07;5m", "\x07\x1b[38:2::1:2:3;5m"),
            ("ab\x1b]0;title", "\x1b[8\rm", "\x1b[39m\r\x1b[8m"),
            ("ab", &long, "\x07\x1b[8m"),
            ("ab", "\x1b[2\rC", "\r\x1b[2C"),
            ("ab", "\x1b[\r?25l", "\r\x1b[?25l"),
        ];
        // The text, the cursor and the style of every cell that holds
        // something, what is on record, the bells and the title.
        let seen = |emu: &Vt100Emulator| {
            let s = emu.snapshot();
            let (cols, rows) = s.size();
            let styles: Vec<(u16, u16, Style)> = (0..rows)
                .flat_map(|row| (0..cols).map(move |col| (row, col)))
                .filter_map(|(row, col)| {
                    let cell = s.cell(row, col)?;
                    (!cell.contents().is_empty()).then(|| (row, col, *cell.style()))
                })
                .collect();
            let unsupported: Vec<String> = s.unsupported().iter().map(String::from).collect();
            let title = s.title().to_owned();
            (s.text(), s.cursor(), styles, unsupported, s.bells(), title)
        };
        for &(before, sgr, equivalent) in cases {
            let stream = format!("{before}{sgr}X\x1b[0mY");
            let expected = seen(&emu_with(
                format!("{before}{equivalent}X\x1b[0mY").as_bytes(),
            ));
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
            assert_eq!(seen(&whole), expected, "{stream:?}");
            assert_eq!(
                seen(&bytewise),
                expected,
                "{stream:?} a character at a time"
            );
            for (cut, _) in stream.char_indices().skip(1) {
                let split = emu_fed_in_pieces(stream.as_bytes(), &[cut]);
                assert_eq!(seen(&split), expected, "{stream:?} split at {cut}");
            }
        }
        let style = |sgr: &str| {
            *emu_with(format!("{sgr}X").as_bytes())
                .snapshot()
                .cell(0, 0)
                .unwrap()
                .style()
        };
        let italic = style("\x1b[3\x07m");
        assert!(italic.italic && !italic.conceal, "{italic:?}");
        let conceal = style("\x1b[8\x07m");
        assert!(conceal.conceal && !conceal.italic, "{conceal:?}");
        assert_eq!(style("\x1b[58;5;1\x07m"), Style::default());
    }

    #[test]
    fn snapshot_carries_out_of_band_terminal_state() {
        let emu = emu_with(b"\x1b]0;my app\x07\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[?1002h");
        let s = emu.snapshot();
        assert_eq!(s.title(), "my app");
        assert!(s.alternate_screen());
        assert!(s.bracketed_paste());
        assert!(s.application_cursor());
        assert_eq!(s.mouse_mode(), MouseMode::ButtonMotion);
    }

    #[test]
    fn snapshot_state_defaults_until_the_app_sets_it() {
        let emu = emu_with(b"plain");
        let s = emu.snapshot();
        assert_eq!(s.title(), "");
        assert!(!s.alternate_screen());
        assert!(!s.bracketed_paste());
        assert!(!s.application_cursor());
        assert_eq!(s.mouse_mode(), MouseMode::None);
    }

    /// `OSC 1 ; name`, the icon name, is listed: nothing models it (#760).
    /// The `OSC 0` that sets icon and title at once is not, since its title
    /// is the tracker's. Which one a string is, is the tracker's word, so
    /// an `OSC 1` and then an `OSC 2` naming the same thing are both what
    /// they are, whatever comes between them: the record took them for one
    /// `OSC 0` when one read carried both, and listed the `OSC 1` when the
    /// read split between them. Whole, split once at every byte, and a byte
    /// at a time.
    #[test]
    fn an_icon_name_is_listed_and_an_osc_0_title_is_set() {
        for (stream, listed, title) in [
            ("\x1b]0;both\x07\x1b]1;tab\x07", &["^[]1;tab"][..], "both"),
            ("\x1b]1;tab\x1b\\\x1b]0;both\x07", &["^[]1;tab"], "both"),
            ("\x1b]1;tab\x07\x1b]2;tab\x07", &["^[]1;tab"], "tab"),
            (
                "\x1b]1;tab\x1b\\\x1b[5G\x1b]2;tab\x1b\\",
                &["^[]1;tab"],
                "tab",
            ),
            ("\x1b]2;tab\x07\x1b]1;tab\x07", &["^[]1;tab"], "tab"),
            ("\x1b]0;same\x07\x1b]0;same\x1b\\", &[], "same"),
            // Listed whole by the backend's own callback, and the word for
            // it does not reach the `OSC 0` after it.
            ("\x1b]1;a;b\x07\x1b]0;next\x07", &["^[]1;a;b"], "next"),
        ] {
            let mut feeds: Vec<Vec<usize>> = vec![Vec::new()];
            feeds.extend((1..stream.len()).map(|cut| vec![cut]));
            feeds.push((1..stream.len()).collect());
            for cuts in &feeds {
                let s = emu_fed_in_pieces(stream.as_bytes(), cuts).snapshot();
                assert_eq!(s.unsupported(), listed, "{stream:?} cut at {cuts:?}");
                assert_eq!(s.title(), title, "{stream:?} cut at {cuts:?}");
            }
        }
    }

    /// That the one unsupported shape is `expected`, and that `body` bytes
    /// of the OSC's content reached vt100. The entry is a prefix since
    /// #695, so the length is the callback's record of it.
    fn assert_one_osc(emu: &Vt100Emulator, expected: &str, body: usize, at: &str) {
        let s = emu.snapshot();
        assert_eq!(s.unsupported(), [expected], "{at}: the entry");
        assert_eq!(
            emu.parser.callbacks().last_osc_len,
            body,
            "{at}: the content vt100 got"
        );
    }

    /// `stream` fed in pieces cut at each of `cuts`, as reads would split it.
    fn emu_fed_in_pieces(stream: &[u8], cuts: &[usize]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        let mut from = 0;
        for &cut in cuts.iter().chain([&stream.len()]) {
            feed_all(&mut emu, &stream[from..cut]);
            from = cut;
        }
        emu
    }

    /// A 0x9C byte inside a DCS does not end it. vte reads the raw byte as
    /// ST in a DCS's data, so “ (`e2 80 9c`), М (`d0 9c`) and U+009C
    /// (`c2 9c`) ended the DCS on the grid and the rest of the payload was
    /// drawn as text, while the tracker kept the string open to its
    /// `ESC \`. xterm decodes UTF-8 first and ignores a C1 control that
    /// came from it (charproc.c 3318-3335). Whole and split at every byte.
    #[test]
    fn a_0x9c_byte_inside_a_dcs_does_not_end_it() {
        for (stream, listed) in [
            ("\x1bP+q\u{201c}abc\x1b\\X", None),
            ("\x1bP+q\u{9c}abc\x1b\\X", None),
            ("\x1bP+q\u{41c}41\x1b\\X", None),
            ("\x1bP1$r\u{201c}abc\x1b\\X", Some("^[P1$r\u{201c}abc")),
            ("\x1bPab\u{9c}cd\x1b\\X", Some("^[Pab\\x9ccd")),
            // Unterminated: nothing of it is drawn, in the line-drawing set
            // or out of it.
            ("\x1b(0\x1bP+q\u{9c}qqq", None),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 30, 0, stream.as_bytes());
            for emu in [whole, bytewise] {
                let s = emu.snapshot();
                let text = if stream.ends_with('X') { "X" } else { "" };
                assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
                assert_eq!(
                    s.unsupported().iter().collect::<Vec<_>>(),
                    listed.into_iter().collect::<Vec<_>>(),
                    "{stream:?}"
                );
            }
        }
    }

    /// A `DCS`, `APC`, `PM` or `SOS` string nothing carried out was
    /// swallowed without a trace: vt100 has no callback for one (#934). It
    /// is listed as an `OSC` is, by its introducer and the first 64 bytes
    /// of its content, however it ended: by its terminator, by an ESC that
    /// starts another sequence, or by CAN or SUB, which are listed
    /// themselves. Between the sequences around it, whole and split at
    /// every byte.
    #[test]
    fn a_string_nothing_carried_out_is_listed() {
        let long = "a".repeat(200);
        let cut = "a".repeat(super::super::unhandled::MAX_STRING_SHAPE);
        let cases = [
            // A tmux passthrough, the older synchronized update, XTSETTCAP
            // and DECUDK.
            ("P", "tmux;abc", "tmux;abc".to_owned()),
            ("P", "=1s", "=1s".to_owned()),
            ("P", "+p544e=61", "+p544e=61".to_owned()),
            ("P", "1|17/0d", "1|17/0d".to_owned()),
            ("_", "abc", "abc".to_owned()),
            ("^", "abc", "abc".to_owned()),
            ("X", "abc", "abc".to_owned()),
            ("P", "", String::new()),
            // The questions are a DCS's, and the pictures a DCS's or an
            // APC's: the same content behind another introducer is neither.
            ("_", "$qm", "$qm".to_owned()),
            ("X", "+q544e", "+q544e".to_owned()),
            ("^", "q#0~-", "q#0~-".to_owned()),
            ("X", "Ga=q,i=1;AAAA", "Ga=q,i=1;AAAA".to_owned()),
            // A control is written out, and the cut falls between two
            // characters.
            (
                "^",
                "a\n\x07\x7f\u{9b}\u{e9}",
                "a^J^G^?\\x9b\u{e9}".to_owned(),
            ),
            ("P", &cut, cut.clone()),
            ("P", &long, format!("{cut}…")),
            (
                "_",
                &format!("{}\u{6771}b", &cut[1..]),
                format!("{}…", &cut[1..]),
            ),
        ];
        for (introducer, content, shape) in &cases {
            for (end, more) in [
                ("\x1b\\", None),
                ("\x1b\x1b\\", None),
                ("\x18", Some("^X")),
                ("\x1a", Some("^Z")),
                ("\x1b[23h", Some("^[[23h")),
                ("\x1b\x1b[23h", Some("^[[23h")),
                ("\x1b\x18", Some("^X")),
            ] {
                let stream = format!("\x1b[21h\x1b{introducer}{content}{end}\x1b[22hX");
                let entry = format!("^[{introducer}{shape}");
                let expected: Vec<&str> = ["^[[21h", &entry]
                    .into_iter()
                    .chain(more)
                    .chain(["^[[22h"])
                    .collect();
                for cut in 0..stream.len() {
                    if !stream.is_char_boundary(cut) {
                        continue;
                    }
                    let mut emu = emu_with(b"");
                    feed_all(&mut emu, &stream.as_bytes()[..cut]);
                    feed_all(&mut emu, &stream.as_bytes()[cut..]);
                    let s = emu.snapshot();
                    assert_eq!(
                        s.unsupported().iter().collect::<Vec<_>>(),
                        expected,
                        "{stream:?} cut at {cut}"
                    );
                    assert_eq!(s.text(), "X\n\n\n", "{stream:?} cut at {cut}");
                }
            }
        }
    }

    /// A string termlens reads is on the list only where it was cut short,
    /// so that nothing carried it out either: a sixel or a kitty image, and
    /// the questions the responder answers or names, `XTGETXRES`
    /// (`DCS + Q`) among them, which was neither named nor listed (#934).
    #[test]
    fn a_string_termlens_reads_is_listed_only_when_it_is_cut_short() {
        for (string, questions) in [
            ("\x1bPq#0;2;0;0;0#0~-", 0),
            ("\x1b_Ga=T,f=24,s=1,v=1;AAAA", 0),
            ("\x1b_Ga=q,i=1;AAAA", 1),
            ("\x1bP+q544e", 1),
            ("\x1bP$qm", 1),
            ("\x1bP+Q616c74", 1),
        ] {
            for (end, cut_short) in [("\x1b\\", false), ("\x1b[m", true), ("\x1bc", true)] {
                let stream = format!("{string}{end}");
                for cut in 0..stream.len() {
                    let mut emu = emu_with(b"");
                    let mut asked = 0;
                    for mut piece in [&stream.as_bytes()[..cut], &stream.as_bytes()[cut..]] {
                        while !piece.is_empty() {
                            let processed = emu.process(piece);
                            if let Some(Stop::Query(_)) = processed.stop {
                                asked += 1;
                            }
                            piece = &piece[processed.consumed..];
                        }
                    }
                    let entry = string.replace('\x1b', "^[");
                    let (listed, questions) = if cut_short {
                        (vec![entry.as_str()], 0)
                    } else {
                        (vec![], questions)
                    };
                    let s = emu.snapshot();
                    let at = format!("{stream:?} cut at {cut}");
                    assert_eq!(s.unsupported().iter().collect::<Vec<_>>(), listed, "{at}");
                    assert_eq!(asked, questions, "{at}");
                }
            }
        }
        // A tmux passthrough doubles every ESC inside it. The first pair
        // ends the string, here as in xterm, and what it wraps is carried
        // out.
        let s = emu_with(b"\x1bPtmux;\x1b\x1b[31mred\x1b\\").snapshot();
        assert_eq!(s.unsupported(), ["^[Ptmux;"]);
        assert_eq!(s.text(), "red\n\n\n");
        assert_eq!(s.cell(0, 0).unwrap().style().fg, Color::Indexed(1));
    }

    #[test]
    fn an_osc_body_past_the_capture_bound_never_reaches_the_parsers() {
        // vte keeps an OSC string whole until its terminator, in each of
        // the two parsers, so an unterminated one grew the process without
        // bound (#694). The tracker keeps 64 KiB of it; the parsers now get
        // exactly that much, which vt100's callback measures, and the entry
        // it leaves is the first 64 bytes of it (#695).
        let cap = super::super::seq::OSC_CAPTURE_MAX;
        let entry = format!(
            "^[]777;{}…",
            "a".repeat(super::super::unhandled::MAX_STRING_SHAPE - "777;".len())
        );
        for terminator in [&b"\x07"[..], b"\x1b\\"] {
            let mut stream = b"\x1b]777;".to_vec();
            stream.resize(stream.len() + cap + 3 * 4096, b'a');
            let st = stream.len();
            stream.extend_from_slice(terminator);
            stream.extend_from_slice(b"DONE");
            // Whole; in reads of 8 KiB, as the reader takes them; at the
            // bound itself, on either side; and between the ESC and the
            // backslash of an ST.
            let at_bound = "\x1b]".len() + cap;
            for cuts in [
                vec![],
                (1..stream.len() / 8192).map(|n| n * 8192).collect(),
                vec![at_bound - 1, at_bound, at_bound + 1],
                vec![st + 1],
            ] {
                let emu = emu_fed_in_pieces(&stream, &cuts);
                let at = format!("{terminator:?}, cut at {cuts:?}");
                assert_one_osc(&emu, &entry, cap, &at);
                assert_eq!(emu.snapshot().text(), "DONE\n\n\n", "{at}");
            }
        }
    }

    /// Whether this process is the calling test run again under a cap on
    /// its data segment, having seen the cap in place. Otherwise that run
    /// is started, as a child of this test binary under `ulimit -d`, and
    /// asserted to pass.
    ///
    /// For a test of a memory bound: without the bound its body holds more
    /// than the cap, which the cap turns into a failed allocation in the
    /// child rather than a machine out of memory. The body runs only where
    /// this returns `true`, so never uncapped.
    #[cfg(target_os = "linux")]
    fn under_data_cap(name: &str, cap_kib: u32) -> bool {
        const CHILD: &str = "TERMLENS_TEST_UNDER_DATA_CAP";
        if std::env::var_os(CHILD).is_some() {
            let limits = std::fs::read_to_string("/proc/self/limits").unwrap();
            let data = limits
                .lines()
                .find(|line| line.starts_with("Max data size"))
                .unwrap();
            let soft = data.split_whitespace().nth(3).unwrap();
            assert_eq!(soft, (u64::from(cap_kib) * 1024).to_string(), "{data}");
            return true;
        }
        let out = std::process::Command::new("sh")
            .args([
                "-c",
                r#"ulimit -c 0 && ulimit -d "$1" && shift && exec "$@""#,
                "sh",
            ])
            .arg(cap_kib.to_string())
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{}\n{stdout}\n{stderr}",
            out.status
        );
        false
    }

    /// A 64 MiB OSC body, fed as the reader feeds it, under a 48 MiB cap:
    /// each parser held the whole body before #694, about 128 MiB together.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_unterminated_osc_body_leaves_memory_bounded() {
        const NAME: &str = "emu::vt100::tests::an_unterminated_osc_body_leaves_memory_bounded";
        if !under_data_cap(NAME, 48 * 1024) {
            return;
        }
        let mut emu = Vt100Emulator::new(24, 80, 1000, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"\x1b]0;");
        let chunk = [b'a'; 8192];
        for _ in 0..(64 << 20) / chunk.len() {
            feed_all(&mut emu, &chunk);
        }
        feed_all(&mut emu, b"\x07DONE");
        let s = emu.snapshot();
        assert_eq!(s.title().len(), super::super::seq::OSC_CAPTURE_MAX - 2);
        assert_eq!(s.row_text(0).trim_end(), "DONE");
    }

    /// A 32 MiB run of CSI parameter bytes that no final byte ends, fed as
    /// the reader feeds it, under a 48 MiB cap: each of the two SGR
    /// rewriters held the whole run before #730, to see whether it was an
    /// SGR, and the child died growing one of them past 16 MiB.
    #[test]
    #[cfg(target_os = "linux")]
    fn an_unterminated_csi_leaves_memory_bounded() {
        const NAME: &str = "emu::vt100::tests::an_unterminated_csi_leaves_memory_bounded";
        if !under_data_cap(NAME, 48 * 1024) {
            return;
        }
        let mut emu = Vt100Emulator::new(24, 80, 1000, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"\x1b[");
        let chunk = [b'1'; 8192];
        for _ in 0..(32 << 20) / chunk.len() {
            feed_all(&mut emu, &chunk);
        }
        feed_all(&mut emu, b"mDONE");
        assert_eq!(emu.snapshot().row_text(0).trim_end(), "DONE");
    }

    #[test]
    fn an_sgr_too_long_to_hold_reads_as_the_same_sgr_written_short() {
        // Past the rewriters' bound a plain CSI is held as vte holds it
        // (#730), so a long SGR draws what its short form draws: in both
        // grids, on record in `unsupported()` or not, fed whole or byte by
        // byte. The zeros pad the first value; past 32 values vte stores
        // nothing more, and a value saturates at 65535.
        let pad = "0".repeat(300);
        let ones = ";1".repeat(31);
        for (long, short) in [
            (format!("{pad}1;3;4mX"), "1;3;4mX".to_owned()),
            (format!("{pad}5;8;9mX"), "5;8;9mX".to_owned()),
            (
                format!("5;8;9mA\x1b[{pad}1mX"),
                "5;8;9mA\x1b[1mX".to_owned(),
            ),
            (
                format!("5;8;9mA\x1b[{pad}25;28mX"),
                "5;8;9mA\x1b[25;28mX".to_owned(),
            ),
            (format!("{pad}38:5:196;9mX"), "38:5:196;9mX".to_owned()),
            (format!("{pad}9:1mX"), "9:1mX".to_owned()),
            (format!("{pad}9{ones};5;0mX"), format!("9{ones}mX")),
            (format!("{pad}99999999;8mX"), "65535;8mX".to_owned()),
        ] {
            let long = format!("\x1b[{long}");
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, long.as_bytes());
            let reference = emu_with(format!("\x1b[{short}").as_bytes());
            assert_eq!(observed(&whole), observed(&reference), "{short:?}");
            assert_eq!(observed(&bytewise), observed(&reference), "{short:?}");
            assert_eq!(
                whole.snapshot().unsupported(),
                reference.snapshot().unsupported(),
                "{short:?}"
            );
        }
        // Spelled out once: the blink before it survives a long `1`.
        let s = emu_with(format!("\x1b[5;8;9mA\x1b[{pad}1mX").as_bytes()).snapshot();
        let x = *s.cell(0, 1).unwrap().style();
        assert!(x.bold && x.blink && x.conceal && x.strikethrough, "{x:?}");
    }

    #[test]
    fn a_csi_too_long_to_hold_is_carried_out_in_both_grids() {
        // Not an SGR: the cursor moves and the cells shift in the shadow as
        // in the grid, which the snapshot's lockstep assertion checks, and
        // blink goes on (#730).
        let pad = "0".repeat(300);
        let stream = format!("\x1b[5mab\x1b[{pad}2;4HXZ\x1b[D\x1b[{pad}2@Y");
        let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
        let s = whole.snapshot();
        assert_eq!(s.text(), "ab\n   XY Z\n\n", "{s}");
        assert!(s.cell(1, 4).unwrap().style().blink, "{s}");
        assert_eq!(observed(&whole), observed(&bytewise));
    }

    #[test]
    fn a_title_past_the_capture_bound_reads_back_capped_and_the_text_after_it_draws() {
        let cap = super::super::seq::OSC_CAPTURE_MAX;
        for terminator in [&b"\x07"[..], b"\x1b\\"] {
            let mut stream = b"\x1b]2;".to_vec();
            stream.resize(stream.len() + 2 * cap, b'T');
            stream.extend_from_slice(terminator);
            stream.extend_from_slice(b"DONE");
            let s = emu_fed_in_pieces(&stream, &[cap, cap + 4]).snapshot();
            assert_eq!(s.title(), "T".repeat(cap - "2;".len()), "{terminator:?}");
            assert_eq!(s.text(), "DONE\n\n\n", "{terminator:?}");
            assert_eq!(s.unsupported(), [] as [&str; 0], "{terminator:?}");
        }
    }

    #[test]
    fn an_osc_at_the_capture_bound_reaches_the_parsers_whole() {
        // Exactly the bound: nothing is withheld, as before #694. The entry
        // is the string's first 64 bytes, as for any long OSC (#695).
        let cap = super::super::seq::OSC_CAPTURE_MAX;
        let body = "b".repeat(cap - "777;".len());
        let stream = format!("\x1b]777;{body}\x07DONE");
        let emu = emu_fed_in_pieces(stream.as_bytes(), &[]);
        let entry = format!(
            "^[]777;{}…",
            &body[..super::super::unhandled::MAX_STRING_SHAPE - "777;".len()]
        );
        assert_one_osc(&emu, &entry, cap, "at the bound");
        assert_eq!(emu.snapshot().text(), "DONE\n\n\n");
    }

    /// Three iTerm2 inline images, each an OSC of 1 MiB, leave three
    /// entries that name them, each at most the shape's bound, where they
    /// left their whole payloads, as far as the 64 KiB the tracker lets
    /// through (#695). The image after them still draws its text.
    #[test]
    fn an_inline_image_is_named_in_unsupported_and_not_kept() {
        let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        for n in 1..=3 {
            let mut image =
                format!("\x1b]1337;File=name=aW1n{n};size=1048576;inline=1:").into_bytes();
            image.resize(image.len() + (1 << 20), b'Q');
            image.push(0x07);
            for chunk in image.chunks(8192) {
                feed_all(&mut emu, chunk);
            }
        }
        feed_all(&mut emu, b"DONE");
        let s = emu.snapshot();
        let entries: Vec<&str> = s.unsupported().iter().collect();
        let bound = "^[]".len() + super::super::unhandled::MAX_STRING_SHAPE + "…".len();
        assert_eq!(
            entries.len(),
            3,
            "{:?}",
            entries.iter().map(|e| e.len()).collect::<Vec<_>>()
        );
        for (n, entry) in (1..).zip(&entries) {
            assert!(entry.len() <= bound, "entry {n} is {} bytes", entry.len());
            assert!(
                entry.starts_with(&format!(
                    "^[]1337;File=name=aW1n{n};size=1048576;inline=1:QQ"
                )) && entry.ends_with('…'),
                "{entry}"
            );
        }
        assert_eq!(s.row_text(0).trim_end(), "DONE");
    }

    /// Feed a stream into an emulator with `scrollback` rows of history.
    fn emu_with_history(scrollback: usize, bytes: &[u8]) -> Vt100Emulator {
        let mut emu =
            Vt100Emulator::new(4, 10, scrollback, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, bytes);
        emu
    }

    #[test]
    fn rows_scrolled_off_the_top_are_retained_in_order() {
        // A 4-row screen fed 7 lines: three scroll off.
        let emu = emu_with_history(100, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\nseven");
        let s = emu.snapshot();
        assert_eq!(s.scrollback_rows(), 3);
        assert_eq!(s.scrollback_text(), "one\ntwo\nthree");
        assert_eq!(s.text(), "four\nfive\nsix\nseven");
        // The assertion an author actually writes: content reached the
        // terminal, wherever it currently sits.
        assert_eq!(s.full_text(), "one\ntwo\nthree\nfour\nfive\nsix\nseven");
        // The visible-screen queries stay visible-screen queries.
        assert!(!s.contains("one"));
        assert!(s.contains("seven"));
    }

    /// Deleting from the top of the main screen scrolls it up, and xterm
    /// keeps the deleted lines as it keeps the ones a line feed scrolls off:
    /// its `DeleteLine` (util.c) saves them where the cursor is on row 0,
    /// wherever the scroll region ends. They were dropped, so an earlier
    /// line was in the history after one of these and not after the other
    /// (#952).
    #[test]
    fn lines_deleted_at_the_top_reach_the_history() {
        let screen = "\x1b[31mone\x1b[m\r\n\x1b[5mtwo\x1b[m\r\nthree\r\nfour";
        for (ops, history, text) in [
            ("\x1b[2S", "one\ntwo", "three\nfour\n\n"),
            ("\x1b[4;1H\n\n", "one\ntwo", "three\nfour\n\n"),
            ("\x1b[H\x1b[2M", "one\ntwo", "three\nfour\n\n"),
            ("\x1b[1;3r\x1b[H\x1b[M", "one", "two\nthree\n\nfour"),
            ("\x1b[2;1H\x1b[M", "", "one\nthree\nfour\n"),
            // From any column of the row, with a wrap pending too, and as
            // many as the region holds at most.
            ("\x1b[1;5H\x1b[0M", "one", "two\nthree\nfour\n"),
            ("\x1b[HABCDEFGHIJ\x1b[M", "ABCDEFGHIJ", "two\nthree\nfour\n"),
            ("\x1b[1;3r\x1b[H\x1b[99M", "one\ntwo\nthree", "\n\n\nfour"),
            // Row 0 above the region, where nothing is deleted, and the
            // alternate screen, which keeps no lines.
            ("\x1b[2;4r\x1b[H\x1b[M", "", "one\ntwo\nthree\nfour"),
            (
                "\x1b[?1049h\x1b[Halt\x1b[H\x1b[M\x1b[?1049l",
                "",
                "one\ntwo\nthree\nfour",
            ),
            // An insert pushes lines off the bottom, which none keeps.
            ("\x1b[H\x1b[2L", "", "\n\none\ntwo"),
        ] {
            let stream = format!("{screen}{ops}");
            for cut in 0..stream.len() {
                let mut emu = Vt100Emulator::new(4, 10, 9, crate::graphics::DEFAULT_CAPTURE, true);
                feed_all(&mut emu, &stream.as_bytes()[..cut]);
                feed_all(&mut emu, &stream.as_bytes()[cut..]);
                let s = emu.snapshot();
                let at = format!("{ops:?} cut at {cut}");
                assert_eq!(s.scrollback_text(), history, "{at}");
                assert_eq!(s.text(), text, "{at}");
                let style = |row| s.scrollback_cell(row, 0).map(|cell| *cell.style());
                if history.starts_with("one") {
                    assert_eq!(style(0).unwrap().fg, Color::Indexed(1), "{at}");
                }
                if history.starts_with("one\ntwo") {
                    assert!(style(1).unwrap().blink, "{at}");
                }
            }
        }
        // At the retention bound the oldest go, as with any other scroll.
        let s = emu_with_history(2, format!("{screen}\x1b[H\x1b[3M").as_bytes()).snapshot();
        assert_eq!(s.scrollback_text(), "two\nthree");
        assert_eq!(s.text(), "four\n\n\n");
    }

    #[test]
    fn full_text_keeps_a_history_of_blank_rows() {
        // The line break between history and screen was written only when
        // the history's text was non-empty, so one blank scrolled-off row
        // (empty text, but a row all the same) vanished from `full_text`
        // while one row of text, or two blank ones, did not (#964).
        for (stream, rows, expected) in [
            (&b"\r\nb\r\nc\r\nd"[..], 1, "\nb\nc\nd"),
            (b"a\r\nb\r\nc\r\nd", 1, "a\nb\nc\nd"),
            (b"\r\n\r\nb\r\nc\r\nd", 2, "\n\nb\nc\nd"),
        ] {
            let mut emu = Vt100Emulator::new(3, 8, 100, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, stream);
            let s = emu.snapshot();
            assert_eq!(s.scrollback_rows(), rows, "{stream:?}");
            assert_eq!(s.text(), "b\nc\nd", "{stream:?}");
            assert_eq!(s.full_text(), expected, "{stream:?}");
            assert_eq!(s.full_text().split('\n').count(), 3 + rows, "{stream:?}");
        }
    }

    #[test]
    fn history_is_bounded_and_drops_its_oldest_rows() {
        // Ten rows, each ending in a newline, on a 4-row screen: seven
        // scroll off (row1..row7) and the cap of 3 keeps the newest three.
        let mut emu = Vt100Emulator::new(4, 10, 3, crate::graphics::DEFAULT_CAPTURE, false);
        for n in 1..=10 {
            feed_all(&mut emu, format!("row{n}\r\n").as_bytes());
        }
        let s = emu.snapshot();
        assert_eq!(s.scrollback_rows(), 3);
        assert_eq!(s.scrollback_text(), "row5\nrow6\nrow7");
        assert_eq!(s.text(), "row8\nrow9\nrow10\n");
        // row1..row4 are past the bound and gone — the honest limit.
        assert!(!s.full_text().contains("row4"));
        assert!(s.full_text().contains("row5"));
    }

    #[test]
    fn a_history_kept_at_the_cap_keeps_advancing() {
        // Once at the cap vt100's length stops changing, so a naive "did
        // the length grow?" check would freeze the history at its first
        // full window: the rows it drops off the front are counted instead.
        let mut emu = Vt100Emulator::new(4, 10, 2, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\n");
        assert_eq!(emu.snapshot().scrollback_text(), "b\nc");
        feed_all(&mut emu, b"g\r\nh\r\n");
        assert_eq!(emu.snapshot().scrollback_text(), "d\ne");
    }

    #[test]
    fn a_hard_reset_keeps_history_across_every_feed_boundary() {
        // The same stream split in different places, which is the whole
        // bug: the mark was compared by length alone, so a feed that put
        // the reset and the following rows together could land on the old
        // mark and skip every new row (#391). Rows from before the reset
        // are recoverable only while vt100 still holds them, so the
        // boundaries around the reset byte are the ones that matter.
        let stream =
            b"1|\r\n2|\r\n3|\r\n4|\r\n5|\r\n6|\r\n\x1bcA|\r\nB|\r\nC|\r\nD|\r\nE|\r\nF|\r\n";
        let expected = "1|\n2|\n3|\nA|\nB|\nC|";
        // All in one feed, inside the pre-reset lines, before the reset,
        // between `ESC` and `c`, right after the reset, inside the rows
        // after it, and split after the end.
        for split in [0, 6, 24, 25, 26, 40, stream.len()] {
            let mut emu = Vt100Emulator::new(4, 20, 20, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, &stream[..split]);
            feed_all(&mut emu, &stream[split..]);
            let screen = emu.snapshot();
            assert_eq!(screen.scrollback_text(), expected, "split at {split}");
            assert_eq!(screen.text(), "D|\nE|\nF|\n", "split at {split}");
        }
    }

    #[test]
    fn retention_off_keeps_nothing() {
        let emu = emu_with_history(0, b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let s = emu.snapshot();
        assert_eq!(s.scrollback_rows(), 0);
        assert_eq!(s.scrollback_text(), "");
        // full_text is then just the visible screen.
        assert_eq!(s.full_text(), s.text());
    }

    /// Every row off the top of the main screen is counted, whatever the
    /// history kept, and one that a taller screen pulls back is not (#955).
    /// The stream says how many there are: its rows end at the cursor, so
    /// the ones above the screen are its line feeds less the cursor's row.
    ///
    /// `ED 3` and RIS take no row from the count: such a row did scroll off,
    /// and the history keeps it through both. What the alternate screen
    /// scrolls off is not in it, since no history is kept of that.
    #[test]
    fn every_row_off_the_top_is_counted_whether_the_history_kept_it_or_not() {
        let mut seed: u64 = 0x0955_5eed;
        let mut next = move |n: u16| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            u16::try_from((seed >> 33) % u64::from(n)).unwrap()
        };
        for scrollback in [0, 1, 5, 300, 1000] {
            for case in 0..20 {
                let capture = crate::graphics::DEFAULT_CAPTURE;
                let mut emu = Vt100Emulator::new(4, 8, scrollback, capture, case % 2 == 1);
                let mut rows = 4;
                // The line feeds since the last RIS, and the rows off by then.
                let (mut fed, mut before) = (0, 0);
                let mut steps = Vec::new();
                for _ in 0..40 {
                    let (n, bytewise) = (1 + next(9), next(2) == 0);
                    let mut feed = |bytes: &str| {
                        for piece in bytes.as_bytes().chunks(if bytewise { 1 } else { 9999 }) {
                            feed_all(&mut emu, piece);
                        }
                    };
                    let step = match next(9) {
                        0..=2 => {
                            feed(&"x\r\n".repeat(n.into()));
                            fed += u64::from(n);
                            "lines"
                        }
                        3 => {
                            feed(&"x\r\n".repeat(700));
                            fed += 700;
                            "700 lines"
                        }
                        4 => {
                            // Up from under a cursor that stays.
                            feed(&format!("\x1b[{n}S"));
                            fed += u64::from(n.min(rows));
                            "SU"
                        }
                        5 => {
                            feed("\x1b[3J");
                            feed("\x1b[?1049halt\n\n\n\n\n\n\n\n\n\x1b[3J\x1b[?1049l");
                            "ED 3"
                        }
                        6 => {
                            feed(["", "\x1b[?1049h\n\n\n\n\n\n\n\n\n"][usize::from(n % 2)]);
                            before = emu.snapshot().rows_scrolled_off();
                            fed = 0;
                            feed_all(&mut emu, b"\x1bc");
                            "RIS"
                        }
                        7 => {
                            rows = 1 + n;
                            emu.set_size(rows, 8);
                            "resize"
                        }
                        _ => {
                            // Behind the alternate screen, and inside a
                            // sequence there, where vt100 alone resizes the
                            // main one, which is as xterm does if shorter.
                            let inside = 1 + n < rows && bytewise;
                            let (open, close) = [("", ""), ("\x1b[", "m")][usize::from(inside)];
                            feed_all(&mut emu, format!("\x1b[?1049h{open}").as_bytes());
                            rows = 1 + n;
                            emu.set_size(rows, 8);
                            feed_all(&mut emu, format!("{close}\x1b[?1049l").as_bytes());
                            "resize behind the alternate screen"
                        }
                    };
                    steps.push((step, n, bytewise));
                    let s = emu.snapshot();
                    let expected = before + fed - u64::from(s.cursor().0);
                    let at = format!("scrollback({scrollback}) after {steps:?}");
                    assert_eq!(s.rows_scrolled_off(), expected, "{at}");
                    assert!(s.scrollback_rows() as u64 <= expected, "{at}");
                }
            }
        }
    }

    #[test]
    fn the_alternate_screen_accumulates_no_history() {
        // A full-screen TUI owns its viewport and should cost nothing for a
        // feature it does not use. vt100 gives the alternate grid zero
        // scrollback of its own, which is what makes retention safe to
        // default on.
        let emu = emu_with_history(
            100,
            b"\x1b[?1049h one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix",
        );
        assert_eq!(emu.snapshot().scrollback_rows(), 0);
    }

    #[test]
    fn leaving_the_alternate_screen_copies_no_history_twice() {
        // The alternate grid has no history, and its length of zero read as
        // the main screen's history emptied: the mark restarted, and every
        // return copied the whole history again (#576). Separate feeds, as
        // a shell, a full-screen program and the shell again write them.
        let mut emu = Vt100Emulator::new(4, 20, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"line1\r\nline2\r\nline3\r\nline4\r\nline5\r\n");
        for _ in 0..2 {
            feed_all(&mut emu, b"\x1b[?1049halt");
            // The history stays on record while the program runs, too.
            assert_eq!(emu.snapshot().scrollback_text(), "line1\nline2");
            feed_all(&mut emu, b"\x1b[?1049l");
        }
        let s = emu.snapshot();
        assert_eq!(s.scrollback_text(), "line1\nline2");
        assert_eq!(s.text(), "line3\nline4\nline5\n");
    }

    #[test]
    fn rows_that_scroll_in_the_read_that_enters_the_alternate_screen_are_kept() {
        // Lines that scroll off and the switch to the alternate screen in
        // one write, as a full-screen program that starts right after
        // printing writes them. The capture ran once, after the whole feed,
        // with the alternate screen up, so it copied nothing — and a reset
        // before the main screen came back lost the rows for good (#622).
        for mode in ["47", "1047", "1049"] {
            for after in ["", "\x1bc"] {
                let stream = format!("l1\r\nl2\r\nl3\r\nl4\r\nl5\x1b[?{mode}hTUI{after}");
                let (whole, bytewise) = whole_and_bytewise(3, 10, 100, stream.as_bytes());
                let label = format!("?{mode}h then {after:?}");
                assert_eq!(whole.snapshot().scrollback_text(), "l1\nl2", "{label}");
                assert_eq!(observed(&whole), observed(&bytewise), "{label}");
            }
        }
    }

    #[test]
    fn a_taller_screen_takes_its_rows_back_from_history() {
        // vt100 0.18 resizes as xterm does: a shorter screen with the cursor
        // on its last row pushes rows into history, and a taller one pulls
        // them back. A row back on the grid leaves the history, or it would
        // be on record twice.
        let mut emu = Vt100Emulator::new(5, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"1\r\n2\r\n3\r\n4\r\nend");
        emu.set_size(3, 10);
        let s = emu.snapshot();
        assert_eq!(s.scrollback_text(), "1\n2");
        assert_eq!(s.text(), "3\n4\nend");
        emu.set_size(5, 10);
        let s = emu.snapshot();
        assert_eq!(s.scrollback_text(), "");
        assert_eq!(s.text(), "1\n2\n3\n4\nend");
        // Scrolling afterwards copies each row once.
        feed_all(&mut emu, b"\r\nf\r\ng");
        assert_eq!(emu.snapshot().full_text(), "1\n2\n3\n4\nend\nf\ng");
    }

    #[test]
    fn a_taller_screen_moves_down_only_by_the_rows_its_history_holds() {
        // xterm's `ScreenResize` (screen.c) moves the screen down by
        // `Min(nrow - oldrow, savedlines)`: the rows it can pull back, and
        // the rest of the new rows go below. vt100 moved it down by every
        // row that ever scrolled, `scrollback(0)` included, and filled the
        // top with blank rows the history never held (#684). The cursor
        // and the saved cursor move with the text: the save is on the `d`.
        for (scrollback, text, history, cursor) in [
            (0, "c\nd\ne\n\n\n", "", (2, 1)),
            (1, "b\nc\nd\ne\n\n", "", (3, 1)),
            (2, "a\nb\nc\nd\ne\n", "", (4, 1)),
            (1000, "a\nb\nc\nd\ne\n", "", (4, 1)),
        ] {
            for styled in [false, true] {
                let mut emu =
                    Vt100Emulator::new(3, 10, scrollback, crate::graphics::DEFAULT_CAPTURE, styled);
                feed_all(
                    &mut emu,
                    b"a\r\nb\r\nc\r\nd\r\n\x1b[5me\x1b[2H\x1b7\x1b[3;2H",
                );
                emu.set_size(6, 10);
                let s = emu.snapshot();
                let at = format!("scrollback({scrollback}), styled {styled}");
                assert_eq!(s.text(), text, "{at}");
                assert_eq!(s.scrollback_text(), history, "{at}");
                assert_eq!((s.cursor().0, s.cursor().1), cursor, "{at}");
                let e = s.find("e").unwrap();
                assert!(s.cell(e.0, e.1).unwrap().style().blink, "{at}");
                let d = s.find("d").unwrap();
                feed_all(&mut emu, b"\x1b8X");
                assert_eq!(emu.snapshot().find("X"), Some(d), "{at}");
                // History carries on from the rows still in it.
                feed_all(&mut emu, b"\x1b[6;1H\r\nf");
                let s = emu.snapshot();
                assert_eq!(s.text().lines().last(), Some("f"), "{at}");
            }
        }
    }

    #[test]
    fn a_taller_screen_moves_the_main_screen_as_xterm_does_behind_the_alternate() {
        // The alternate screen keeps no history, so it grows at the
        // bottom; the main screen behind it moves down only by the rows
        // its history holds, as when it is on display (#684). After the
        // exit of `1049` the cursor is back after the `e`; `47` saves
        // nothing and keeps the cursor where the alternate screen left it,
        // as xterm does (#820).
        for (scrollback, saved, kept) in [
            (0, "c\nd\neX\n\n\n", "c  X\nd\ne\n\n\n"),
            (1, "b\nc\nd\neX\n\n", "b  X\nc\nd\ne\n\n"),
            (1000, "a\nb\nc\nd\neX\n", "a  X\nb\nc\nd\ne\n"),
        ] {
            for (enter, text) in [("\x1b[?1049h", saved), ("\x1b[?47h", kept)] {
                let mut emu =
                    Vt100Emulator::new(3, 10, scrollback, crate::graphics::DEFAULT_CAPTURE, false);
                feed_all(&mut emu, b"a\r\nb\r\nc\r\nd\r\ne");
                feed_all(&mut emu, format!("{enter}\x1b[2J\x1b[HTUI").as_bytes());
                emu.set_size(6, 10);
                let s = emu.snapshot();
                assert_eq!(s.text(), "TUI\n\n\n\n\n", "{enter:?}");
                assert_eq!((s.cursor().0, s.cursor().1), (0, 3), "{enter:?}");
                feed_all(&mut emu, format!("{}X", enter.replace('h', "l")).as_bytes());
                let s = emu.snapshot();
                assert_eq!(s.text(), text, "scrollback({scrollback}), {enter:?}");
            }
        }
    }

    #[test]
    fn a_taller_resize_inside_a_sequence_leaves_the_sequence_whole() {
        // Behind the alternate screen the main grid is resized through
        // bytes, which would cut a sequence a read left open; inside one it
        // is resized as vt100 resizes it, and the sequence completes as it
        // was written (#684).
        for (open, close) in [
            ("\x1b]0;tit", "le\x07X"),
            ("\x1b[3", "1mX"),
            ("\x1b", "[31mX"),
            ("\x1bP", "q#0;2;0;0;0\x1b\\X"),
        ] {
            let mut emu = Vt100Emulator::new(3, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(
                &mut emu,
                format!("a\r\nb\r\nc\r\nd\x1b[?1049h\x1b[H{open}").as_bytes(),
            );
            emu.set_size(6, 10);
            feed_all(&mut emu, close.as_bytes());
            let s = emu.snapshot();
            assert_eq!(s.text().trim_end(), "X", "{open:?}");
            if open.contains(']') {
                assert_eq!(s.title(), "title");
            }
            if open.contains('[') || close.starts_with('[') {
                assert_eq!(
                    s.cell(0, 0).unwrap().style().fg,
                    Color::Indexed(1),
                    "{open:?}"
                );
            }
        }
    }

    #[test]
    fn rows_back_from_history_keep_the_attributes_the_shadow_carries() {
        // Blink lives in the attribute shadow, a second parser. Its grid
        // must get the same rows back from history as the primary's, or a
        // snapshot after the resize trips the shadow's lockstep assertion
        // and reads attributes off the wrong rows. Styled history off, the
        // default: the shadow used to keep no history then.
        for styled in [false, true] {
            let mut emu = Vt100Emulator::new(5, 10, 100, crate::graphics::DEFAULT_CAPTURE, styled);
            feed_all(&mut emu, b"\x1b[5m1\x1b[0m\r\n2\r\n3\r\n4\r\nend");
            emu.set_size(3, 10);
            emu.set_size(5, 10);
            let s = emu.snapshot();
            assert_eq!(s.text(), "1\n2\n3\n4\nend", "styled history {styled}");
            assert!(
                s.cell(0, 0).is_some_and(|c| c.style().blink),
                "styled history {styled}"
            );
            assert!(
                s.cell(1, 0).is_some_and(|c| !c.style().blink),
                "styled history {styled}"
            );
        }
    }

    #[test]
    fn a_resize_round_trip_keeps_a_soft_wrap_and_the_shadow_in_step() {
        // Wider and shorter, then back: the rows the first resize pushes
        // into history are narrower than the screen, and reading them made
        // vt100 widen them and clear their wrap flags — in the primary
        // only, without styled history, so the second resize pulled
        // different rows back into the two grids and the lockstep
        // assertion fired; and with both moved, the soft wrap was gone
        // (#620).
        //
        // A history at its retention bound used to be read again whole by
        // every capture, the one the next output runs included, and that
        // read widened the narrow row too (#671): the last cases redraw a
        // row between the two resizes, which scrolls nothing.
        let at_bound = "x1\r\nx2\r\nx3\r\nx4\r\n";
        for (styled, scrollback, before, between) in [
            (false, 100, "", ""),
            (true, 100, "", ""),
            (false, 3, at_bound, ""),
            (false, 3, at_bound, "\rREADY"),
            (true, 3, at_bound, "\rREADY"),
        ] {
            let label = format!("styled history {styled}, {scrollback} rows, then {between:?}");
            let mut emu =
                Vt100Emulator::new(6, 10, scrollback, crate::graphics::DEFAULT_CAPTURE, styled);
            feed_all(
                &mut emu,
                format!("{before}l1\r\nl2\r\nAAAAAAAAAABBBBB\r\nl4\r\nREADY").as_bytes(),
            );
            assert!(emu.snapshot().row_wrapped(2), "{label}");
            emu.set_size(3, 20);
            let s = emu.snapshot();
            assert_eq!(s.scrollback_text(), "l1\nl2\nAAAAAAAAAA", "{label}");
            assert_eq!(s.text(), "BBBBB\nl4\nREADY", "{label}");
            feed_all(&mut emu, between.as_bytes());
            emu.set_size(6, 10);
            let s = emu.snapshot();
            assert_eq!(s.text(), "l1\nl2\nAAAAAAAAAA\nBBBBB\nl4\nREADY", "{label}");
            assert!(s.row_wrapped(2), "{label}: {s}");
            assert_eq!(
                s.logical_text(),
                "l1\nl2\nAAAAAAAAAABBBBB\nl4\nREADY",
                "{label}"
            );
        }
    }

    #[test]
    fn a_history_at_its_bound_copies_only_the_rows_that_scrolled() {
        // At the bound vt100 drops a row off the front for every row it
        // takes at the back, so its length says nothing; the rows it drops
        // are counted instead, and only the new ones are read (#671). The
        // narrow row a resize pushed is never read again, so it keeps its
        // soft wrap when a taller screen pulls it back — while rows keep
        // scrolling at the bound in between.
        for styled in [false, true] {
            let mut emu = Vt100Emulator::new(6, 10, 3, crate::graphics::DEFAULT_CAPTURE, styled);
            feed_all(
                &mut emu,
                b"x1\r\nx2\r\nx3\r\nx4\r\nl1\r\nl2\r\nAAAAAAAAAABBBBB\r\nl4\r\nREADY",
            );
            emu.set_size(3, 20);
            assert_eq!(emu.snapshot().scrollback_text(), "l1\nl2\nAAAAAAAAAA");
            // One row scrolls off at the bound, and `l1` is dropped for it.
            feed_all(&mut emu, b"\r\nnext");
            let s = emu.snapshot();
            assert_eq!(
                s.scrollback_text(),
                "l2\nAAAAAAAAAA\nBBBBB",
                "styled history {styled}"
            );
            assert_eq!(s.text(), "l4\nREADY\nnext", "styled history {styled}");
            emu.set_size(6, 10);
            let s = emu.snapshot();
            assert_eq!(s.scrollback_text(), "", "styled history {styled}");
            assert_eq!(
                s.text(),
                "l2\nAAAAAAAAAA\nBBBBB\nl4\nREADY\nnext",
                "styled history {styled}"
            );
            assert!(s.row_wrapped(1), "styled history {styled}: {s}");
            assert_eq!(
                s.logical_text(),
                "l2\nAAAAAAAAAABBBBB\nl4\nREADY\nnext",
                "styled history {styled}"
            );
        }
    }

    #[test]
    fn a_history_at_its_bound_keeps_rows_wider_than_a_narrowed_screen() {
        // Read again whole at the bound, the history was read at the width
        // the screen had then: after a narrower resize, the next output cut
        // every retained row to it. A row is read once now, as it scrolled
        // off (#671).
        let mut emu = Vt100Emulator::new(4, 10, 2, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"0123456789\r\nabcdefghij\r\nx\r\ny\r\nz\r\nw");
        assert_eq!(emu.snapshot().scrollback_text(), "0123456789\nabcdefghij");
        emu.set_size(4, 5);
        feed_all(&mut emu, b"\r\nv");
        assert_eq!(emu.snapshot().scrollback_text(), "abcdefghij\nx");
    }

    #[test]
    fn a_shorter_wider_resize_leaves_the_cursor_where_vt100_puts_it() {
        // The rows a shorter screen pushes are copied off the grid before
        // the resize, so the resize itself is vt100's, in one step. Made in
        // two — the height, then the width — it clamped a cursor pending
        // wrap to the old last column, and the next character overwrote the
        // one before it.
        let stream = b"1\r\n2\r\n3\r\nabcde";
        let mut emu = Vt100Emulator::new(4, 5, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, stream);
        emu.set_size(3, 8);
        feed_all(&mut emu, b"X");
        let mut raw = ::vt100::Parser::new(nz(4), nz(5), 100);
        raw.process(stream);
        raw.set_size(nz(3), nz(8));
        raw.process(b"X");
        let s = emu.snapshot();
        assert_eq!(s.text(), "2\n3\nabcdeX");
        assert_eq!(s.text(), raw.screen().contents());
        assert_eq!(
            emu.parser.screen().cursor_position(),
            raw.screen().cursor_position()
        );
        assert_eq!(s.scrollback_text(), "1");
    }

    /// A shorter resize takes rows off the hidden screen by the cursor that
    /// screen was left with, and what the main one loses at the top goes to
    /// its history. xterm goes by the one cursor it has for both screens,
    /// and saves nothing of the hidden one (`Reallocate`, screen.c), so a
    /// shell behind a full-screen program loses its text there. That is not
    /// followed, and `Terminal::resize` and LIMITATIONS say so (#966).
    #[test]
    fn a_shorter_resize_goes_by_each_screen_s_own_cursor() {
        for (before, after, text, history) in [
            // The main screen with its prompt on the last row, behind a
            // program with its cursor on the top row, and on the bottom one.
            (
                "a\r\nb\r\nc\r\nd\x1b[?1049h\x1b[H1\r\n2\r\n3\r\n4\x1b[H",
                "\x1b[?1049l",
                "c\nd",
                "a\nb",
            ),
            (
                "a\r\nb\r\nc\r\nd\x1b[?1049h\x1b[H1\r\n2\r\n3\r\n4",
                "\x1b[?1049l",
                "c\nd",
                "a\nb",
            ),
            // The program's own rows, which reach no history.
            ("\x1b[?1049h\x1b[H1\r\n2\r\n3\r\n4\x1b[H", "", "1\n2", ""),
            ("\x1b[?1049h\x1b[H1\r\n2\r\n3\r\n4", "", "3\n4", ""),
            // The alternate screen left on its last row, behind a cursor on
            // the top row, and left on its top row, behind one on the last.
            (
                "\x1b[?47h\x1b[H1\r\n2\r\n3\r\n4\x1b[?47l\x1b[H",
                "\x1b[?47h",
                "3\n4",
                "",
            ),
            // There the main screen pushes two blank rows of its own.
            (
                "\x1b[?47h\x1b[H1\r\n2\r\n3\r\n4\x1b[H\x1b[?47l\x1b[4;1H",
                "\x1b[?47h",
                "1\n2",
                "\n",
            ),
        ] {
            let mut emu = Vt100Emulator::new(4, 8, 9, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, before.as_bytes());
            emu.set_size(2, 8);
            feed_all(&mut emu, after.as_bytes());
            let s = emu.snapshot();
            assert_eq!(s.text(), text, "{before:?}");
            assert_eq!(s.scrollback_text(), history, "{before:?}");
        }
    }

    #[test]
    fn a_resize_while_the_alternate_screen_is_up_keeps_the_rows_still_in_history() {
        // At the bound, a shorter main screen pushed `g1` and dropped `a`,
        // and a taller one pulled `g1` back, all while a full-screen program
        // had the alternate screen up. The history came back one shorter,
        // and the copy took that as the newest row pulled back: it dropped
        // `c`, which vt100 still held, and kept `a`. Counting what vt100
        // drops from the front tells the two ends apart (#671).
        //
        // Each resize is now settled as it is made, with the main grid on
        // display (#678): `g1` is copied as it is pushed, which drops `a`
        // from the copy at its bound, and leaves it when it comes back. The
        // copy is then the terminal's own history, as it is after the same
        // resizes with the main screen up.
        let mut emu = Vt100Emulator::new(4, 10, 3, crate::graphics::DEFAULT_CAPTURE, false);
        let mut shown = Vt100Emulator::new(4, 10, 3, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"a\r\nb\r\nc\r\ng1\r\ng2\r\ng3\r\ng4");
        feed_all(&mut shown, b"a\r\nb\r\nc\r\ng1\r\ng2\r\ng3\r\ng4");
        assert_eq!(emu.snapshot().scrollback_text(), "a\nb\nc");
        feed_all(&mut emu, b"\x1b[?1049hTUI");
        for emu in [&mut emu, &mut shown] {
            emu.set_size(3, 10);
            emu.set_size(4, 10);
        }
        feed_all(&mut emu, b"\x1b[?1049l");
        let s = emu.snapshot();
        assert_eq!(s.scrollback_text(), "b\nc");
        assert_eq!(s.full_text(), "b\nc\ng1\ng2\ng3\ng4");
        assert_eq!(observed(&emu), observed(&shown));
        // And the copy carries on from there.
        feed_all(&mut emu, b"\r\ng5");
        assert_eq!(emu.snapshot().scrollback_text(), "b\nc\ng1");
    }

    #[test]
    fn rows_a_resize_pushes_behind_the_alternate_screen_keep_their_own_width() {
        // Each resize is settled as it is made, the main grid on display,
        // as if the alternate screen were not up (#678). Before, the
        // resize was settled when the main screen came back: a row pushed
        // meanwhile was read at the width the screen had then, and a row
        // pulled back and pushed again cut to a narrower screen kept the
        // text it was first copied with.
        let width = |s: &Screen, row: usize| {
            (0..)
                .take_while(|&c| s.scrollback_cell(row, c).is_some())
                .count()
        };
        for (resizes, history, widths) in [
            // `b` pushed at 4 columns, then read back at 8.
            (&[(3, 4), (2, 4), (2, 8)][..], "12345678\nb", &[8, 4][..]),
            // Pulled back at 8, cut to 4 and pushed again.
            (&[(4, 8), (4, 4), (3, 4)][..], "1234", &[4][..]),
        ] {
            let stream = b"12345678\r\nb\r\nc\r\nd";
            let mut emu = Vt100Emulator::new(3, 8, 5, crate::graphics::DEFAULT_CAPTURE, true);
            let mut shown = Vt100Emulator::new(3, 8, 5, crate::graphics::DEFAULT_CAPTURE, true);
            feed_all(&mut emu, stream);
            feed_all(&mut shown, stream);
            feed_all(&mut emu, b"\x1b[?1049hTUI");
            for &(rows, cols) in resizes {
                emu.set_size(rows, cols);
                shown.set_size(rows, cols);
            }
            feed_all(&mut emu, b"\x1b[?1049l");
            let (s, t) = (emu.snapshot(), shown.snapshot());
            assert_eq!(s.scrollback_text(), history, "{resizes:?}");
            assert_eq!(t.scrollback_text(), history, "{resizes:?}");
            let got: Vec<usize> = (0..s.scrollback_rows()).map(|row| width(&s, row)).collect();
            assert_eq!(got, widths, "{resizes:?}");
            assert_eq!(observed(&emu), observed(&shown), "{resizes:?}");
        }
    }

    #[test]
    fn a_history_at_its_bound_is_the_terminal_s_own_through_any_scroll_or_resize() {
        // The copy against vt100's own history, read the slow way, after
        // every step of a seeded sweep that keeps the history at a small
        // bound: line feeds, wraps, scroll-ups, scroll regions (which keep
        // no history), resizes both ways, the alternate screen, RIS and
        // ED 3. A miscount of the rows vt100 dropped would put the copy out
        // of step (#671), and the snapshot's lockstep assertion checks the
        // shadow on the way.
        //
        // The copy outlives vt100's history by design across RIS and ED 3,
        // so from the first of those on vt100's history must be the copy's
        // newest rows rather than all of it. A resize while the alternate
        // screen hides the main one is compared as exactly as any other: a
        // row it pushes is copied at its own width, and a row it pulls back
        // and pushes again at another width is copied again (#678).
        const PIECES: &[&str] = &[
            "a",
            "bc",
            "\r\n",
            "\n",
            "AAAAAAAAAAAAAAAAAAAAAAA",
            "\x1b[S",
            "\x1b[3S",
            "\x1b[2;3r",
            "\x1b[r",
            "\x1b[H",
            "\x1b[99;1H",
            "\x1b[K",
            // The rest only in the second half of the sweep, so the first
            // half holds the copy to all of vt100's history throughout.
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1bc",
            "\x1b[3J",
        ];
        let plain = PIECES.iter().position(|&p| p == "\x1b[?1049h").unwrap();
        // vt100's history as text, each row whole: a row keeps the width it
        // was pushed at, and the copy keeps the text it read then, so the
        // screen's width now is the wrong one to read it at.
        fn reference(parser: &mut ::vt100::Parser) -> Vec<String> {
            let screen = parser.screen_mut();
            let (rows, _) = size(screen);
            let len = screen.scrollback_len();
            let mut lines = Vec::new();
            let mut i = 0;
            while i < len {
                screen.set_scrollback(len - i);
                let take = (len - i).min(usize::from(rows));
                lines.extend(
                    screen
                        .rows(0, u16::MAX)
                        .take(take)
                        .map(|l| l.trim_end().to_owned()),
                );
                i += take;
            }
            screen.set_scrollback(0);
            lines
        }
        let mut seed: u64 = 0x0671_5eed;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };
        for case in 0..600 {
            let styled = case % 2 == 1;
            let pieces = if case < 300 { &PIECES[..plain] } else { PIECES };
            let (mut rows, mut cols) = (4, 8);
            let mut emu =
                Vt100Emulator::new(rows, cols, 5, crate::graphics::DEFAULT_CAPTURE, styled);
            let mut raw = ::vt100::Parser::new(nz(rows), nz(cols), 5);
            // Whether the copy is vt100's history, or only ends with it.
            let mut exact = true;
            // The region set, one-based, as termlens carries it.
            let mut margins: Option<(u16, u16)> = None;
            // Whether the main screen's save, which `1049l` restores, was
            // made pending wrap, and whether a resize has cut it since in
            // vt100's slot: termlens keeps it pending at the new width, as
            // xterm's save keeps its wrap flag.
            let (mut save_pending, mut save_cut) = (false, false);
            for step in 0..40 {
                let alternate = raw.screen().alternate_screen();
                if next(5) == 0 {
                    let was = (rows, cols);
                    rows = 2 + u16::try_from(next(5)).unwrap();
                    cols = 3 + u16::try_from(next(10)).unwrap();
                    if (rows, cols) != was {
                        margins = None;
                        save_cut = save_pending;
                    }
                    // The reference resizes as termlens does, which is
                    // vt100's but for where a taller screen's new rows go
                    // (#684): the rows each history holds are the same.
                    // Behind the alternate screen the main grid is resized
                    // on display, and its history read then (#678).
                    emu.set_size(rows, cols);
                    let wrapped = raw.screen().cursor_position().1 >= was.1;
                    if alternate {
                        raw.process(SHOW_MAIN_GRID);
                    }
                    resize_as_xterm(&mut raw, rows, cols);
                    if alternate {
                        raw.process(SHOW_ALTERNATE_GRID);
                    }
                    // And keeps a pending wrap through a resize no wider,
                    // drawing the last column again (#814). A blank one
                    // gets a space, which reads as the blank does and
                    // leaves the cursor pending as termlens does, its save
                    // untouched.
                    let (row, col) = raw.screen().cursor_position();
                    if wrapped && col < cols && cols <= was.1 {
                        let last = raw
                            .screen()
                            .cell(row, cols - 1)
                            .unwrap()
                            .contents()
                            .to_owned();
                        let last = if last.is_empty() { " " } else { &last };
                        raw.process(format!("\x1b[{cols}G{last}").as_bytes());
                    }
                } else {
                    let piece = pieces[next(pieces.len())];
                    feed_all(&mut emu, piece.as_bytes());
                    // The reference erases as termlens does, which is
                    // xterm's: at a pending wrap, from the last column
                    // (#809).
                    let pending = raw.screen().cursor_position().1 >= cols;
                    // A line feed at a pending wrap goes down from the last
                    // column, as xterm's does (#814).
                    if piece == "\n" && pending {
                        raw.process(format!("\x1b[{cols}G").as_bytes());
                    }
                    // And sets a region as xterm does: one whose bottom is
                    // not below its top is ignored, and a region set homes
                    // the cursor to row 0 (#821).
                    let region = piece.ends_with('r');
                    let before = raw.screen().cursor_position();
                    if piece == "\x1b[3J" && alternate {
                        // The lines ED 3 erases are the main screen's,
                        // whichever screen is up (#954).
                        raw.process(SHOW_MAIN_GRID);
                        raw.process(piece.as_bytes());
                        raw.process(SHOW_ALTERNATE_GRID);
                    } else if !region || piece == "\x1b[r" || rows > 2 {
                        raw.process(piece.as_bytes());
                        if region {
                            raw.process(b"\x1b[H");
                            margins = (piece != "\x1b[r").then_some((2, 3));
                        }
                    }
                    if piece == "\x1bc" {
                        margins = None;
                        (save_pending, save_cut) = (false, false);
                    }
                    // And carries the cursor and the region across a
                    // switch of screens (#820): the cursor from before
                    // `1049h`, with no wrap pending, and the one `1049l`
                    // restored, which a save and a restore keep across the
                    // region's homing here.
                    if piece.starts_with("\x1b[?1049") {
                        let set = margins.map_or_else(
                            || "\x1b[r".to_owned(),
                            |(top, bottom)| format!("\x1b[{top};{bottom}r"),
                        );
                        if piece.ends_with('h') {
                            let (row, col) = (before.0 + 1, before.1.min(cols - 1) + 1);
                            raw.process(format!("{set}\x1b[{row};{col}H").as_bytes());
                            if !alternate {
                                (save_pending, save_cut) = (pending, false);
                            }
                        } else {
                            if save_pending && save_cut {
                                let row = raw.screen().cursor_position().0;
                                let last = raw
                                    .screen()
                                    .cell(row, cols - 1)
                                    .unwrap()
                                    .contents()
                                    .to_owned();
                                let last = if last.is_empty() { " " } else { &last };
                                raw.process(format!("\x1b[{cols}G{last}").as_bytes());
                            }
                            raw.process(format!("\x1b7{set}\x1b8").as_bytes());
                        }
                    }
                    if piece == "\x1b[K" && pending {
                        raw.process(format!("\x1b[{cols}G\x1b[K").as_bytes());
                    }
                    if piece == "\x1bc" || piece == "\x1b[3J" {
                        exact = false;
                    }
                }
                let s = emu.snapshot();
                let ours = s.scrollback_text();
                let ours: Vec<&str> = if s.scrollback_rows() == 0 {
                    Vec::new()
                } else {
                    ours.split('\n').collect()
                };
                let theirs = reference(&mut raw);
                let theirs: Vec<&str> = theirs.iter().map(String::as_str).collect();
                let at = format!("case {case}, step {step}: {ours:?} against {theirs:?}");
                assert!(ours.len() <= 5, "{at}");
                // vt100's accessors read the grid on display, and the
                // alternate one has no history to compare with.
                if raw.screen().alternate_screen() {
                } else if exact {
                    assert_eq!(ours, theirs, "{at}");
                } else {
                    assert!(ours.ends_with(&theirs), "{at}");
                }
                let grid: Vec<String> = raw
                    .screen()
                    .rows(0, cols)
                    .map(|l| l.trim_end().to_owned())
                    .collect();
                assert_eq!(s.text(), grid.join("\n"), "{at}");
            }
        }
    }

    #[test]
    fn a_resize_while_the_alternate_screen_is_up_is_settled_on_return() {
        // The resize reaches the main screen's grid too, out of sight: rows
        // come back out of its history while the alternate screen is shown,
        // and the copy catches up when the main screen is read again.
        let mut emu = Vt100Emulator::new(5, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"1\r\n2\r\n3\r\n4\r\nend");
        emu.set_size(3, 10);
        assert_eq!(emu.snapshot().scrollback_text(), "1\n2");
        feed_all(&mut emu, b"\x1b[?1049hfull screen");
        emu.set_size(5, 10);
        feed_all(&mut emu, b"\x1b[?1049l");
        let s = emu.snapshot();
        assert_eq!(s.scrollback_text(), "");
        assert_eq!(s.full_text(), "1\n2\n3\n4\nend");
    }

    #[test]
    fn leaving_the_alternate_screen_settles_a_taller_resize_before_new_rows() {
        // A taller resize while the alternate screen is up pulls `L1` back
        // out of the main screen's history. Leaving it and scrolling `NEW1`
        // off in one feed left the history its old length: the pop and the
        // push cancelled, so the copy kept `L1`, a row now on the grid and
        // then erased, and never took `NEW1` — unless the read happened to
        // split right after the exit (#682). Every split, every spelling.
        for (enter, exit) in [
            ("\x1b[?1049h", "\x1b[?1049l"),
            ("\x1b[?1047h", "\x1b[?1047l"),
            ("\x1b[?47h", "\x1b[?47l"),
            ("\x1b[?1049h", "\x1b[?25;1049l"),
        ] {
            let tail = format!("{exit}\x1b[2J\x1b[HNEW1\r\nNEW2\r\nNEW3\r\nNEW4\r\nNEW5");
            for styled in [false, true] {
                for split in 0..=tail.len() {
                    let mut emu =
                        Vt100Emulator::new(3, 10, 100, crate::graphics::DEFAULT_CAPTURE, styled);
                    feed_all(&mut emu, format!("L1\r\nL2\r\nL3\r\nL4{enter}").as_bytes());
                    emu.set_size(4, 10);
                    feed_all(&mut emu, &tail.as_bytes()[..split]);
                    feed_all(&mut emu, &tail.as_bytes()[split..]);
                    let s = emu.snapshot();
                    let at = format!("{exit:?}, styled {styled}, split at {split}");
                    assert_eq!(s.scrollback_text(), "NEW1", "{at}");
                    assert_eq!(s.text(), "NEW2\nNEW3\nNEW4\nNEW5", "{at}");
                }
            }
        }
    }

    #[test]
    fn erasing_the_saved_lines_restarts_the_mark_and_keeps_the_copy() {
        // ED 3 (`CSI 3 J`, which `clear` sends) empties vt100's history. More
        // rows scrolling in the same write than the mark held must all be
        // copied: read by length alone, the history looked like it had
        // grown past the mark, and the first rows after the erase were
        // skipped. The rows copied before the erase are kept, as for RIS.
        let stream = b"a\r\nb\r\nc\r\nd\r\ne\r\n\x1b[3J1\r\n2\r\n3\r\n4\r\n5\r\n6";
        let erase = stream.iter().position(|&b| b == 0x1b).unwrap();
        // One feed, split before the erase, inside it, and after it.
        for split in [stream.len(), erase, erase + 2, erase + 4, erase + 6] {
            let mut emu = Vt100Emulator::new(4, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, &stream[..split]);
            feed_all(&mut emu, &stream[split..]);
            let s = emu.snapshot();
            assert_eq!(
                s.scrollback_text(),
                "a\nb\nc\nd\ne\n1\n2",
                "split at {split}"
            );
            assert_eq!(s.text(), "3\n4\n5\n6", "split at {split}");
        }
    }

    /// DECSED 3 and the sub-parameter form erase vt100's history exactly as
    /// `CSI 3 J` does, and keep termlens's copy exactly as it does: before
    /// #621 the tracker missed both, read the emptied history as rows pulled
    /// back onto the screen, and popped the copy.
    #[test]
    fn every_spelling_of_erase_saved_lines_keeps_the_copy() {
        for erase in [&b"\x1b[3J"[..], b"\x1b[?3J", b"\x1b[3:1J"] {
            let mut emu = Vt100Emulator::new(3, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, b"l1\r\nl2\r\nl3\r\nl4\r\nl5");
            feed_all(&mut emu, erase);
            let s = emu.snapshot();
            let erase = String::from_utf8_lossy(erase);
            assert_eq!(s.scrollback_text(), "l1\nl2", "{erase:?}");
            assert_eq!(s.text(), "l3\nl4\nl5", "{erase:?}");
            // And the mark starts over: what scrolls next is copied once.
            feed_all(&mut emu, b"\r\nl6");
            assert_eq!(emu.snapshot().scrollback_text(), "l1\nl2\nl3", "{erase:?}");
        }
    }

    /// The saved lines are the terminal's, not a screen's: `CSI 3 J` erases
    /// them whichever screen is up, as xterm's `do_erase_display` (util.c)
    /// sets `savedlines` to 0. vt100 empties the history of the grid on
    /// display, and the alternate grid has none, so sent there it left the
    /// main screen's, and a taller resize pulled the erased lines back onto
    /// it (#954). The rows termlens has copied outlive it on either screen.
    #[test]
    fn erasing_saved_lines_on_either_screen_leaves_a_resize_none_to_pull_back() {
        let (kept, grown) = ("a\nb", "c\nd\ne\n\n");
        for (clear, text, history, grown) in [
            ("\x1b[3J", "c\nd\ne", kept, grown),
            ("\x1b[?1049h\x1b[3J\x1b[?1049l", "c\nd\ne", kept, grown),
            (
                "\x1b[?1049htui\x1b[?3J\x1b[H\x1b[?1049l",
                "c\nd\ne",
                kept,
                grown,
            ),
            ("\x1b[?47h\x1b[3:1J\x1b[?47l", "c\nd\ne", kept, grown),
            // Still on the alternate screen when the window grows.
            ("\x1b[?1049h\x1b[Htui\x1b[3J", "tui\n\n", kept, grown),
            // A row that scrolls off after it is copied, and pulled back.
            (
                "\x1b[?1049h\x1b[3J\x1b[?1049l\r\nf",
                "d\ne\nf",
                "a\nb\nc",
                "c\nd\ne\nf\n",
            ),
        ] {
            let stream = format!("a\r\nb\r\nc\r\nd\r\ne{clear}");
            for (cut, styled) in (0..stream.len()).flat_map(|cut| [(cut, false), (cut, true)]) {
                let mut emu = Vt100Emulator::new(3, 8, 9, crate::graphics::DEFAULT_CAPTURE, styled);
                feed_all(&mut emu, &stream.as_bytes()[..cut]);
                feed_all(&mut emu, &stream.as_bytes()[cut..]);
                let at = format!("{clear:?} cut at {cut}, styled {styled}");
                let s = emu.snapshot();
                assert_eq!(s.text(), text, "{at}");
                assert_eq!(s.scrollback_text(), history, "{at}");
                emu.set_size(5, 8);
                feed_all(&mut emu, b"\x1b[?1049l");
                let s = emu.snapshot();
                assert_eq!(s.text(), grown, "after a resize, {at}");
                assert_eq!(s.scrollback_text(), kept, "after a resize, {at}");
            }
        }
    }

    #[test]
    fn narrowing_through_a_wide_character_leaves_a_row_that_can_be_erased() {
        // vt100 0.16 kept the cut character marked wide after a resize took
        // its second column, and the next write that cleared the row read
        // past its end and panicked the emulator (#577). Each eraser is
        // a separate way of reaching that cell.
        for eraser in [
            &b"\r\x1b[K"[..],
            b"\x1b[J",
            b"\x1b[1;3H\x1b[P",
            b"\x1b[1;3H\x1b[X",
            b"\x1b[1;3Hx",
        ] {
            let mut emu = Vt100Emulator::new(3, 4, 0, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, "ab\u{6f22}".as_bytes());
            emu.set_size(3, 3);
            feed_all(&mut emu, eraser);
            let s = emu.snapshot();
            assert_eq!(s.cols(), 3, "{eraser:?}");
            assert!(
                !s.row_text(0).contains('\u{6f22}'),
                "{eraser:?}: {:?}",
                s.row_text(0)
            );
        }
    }

    /// IND (`ESC D`) and NEL (`ESC E`) were ignored: vt100 has no arm for
    /// either, and the text after one went on along the row it meant to
    /// leave (#816). xterm's `CASE_IND` is `xtermIndex`, which scrolls at
    /// the bottom margin as a line feed does, and `CASE_NEL` is that and a
    /// carriage return (charproc.c 5430 and 5449). Whole and split at
    /// every byte; neither is listed.
    #[test]
    fn ind_and_nel_move_down_and_scroll_at_the_bottom_margin() {
        for (stream, text, cursor) in [
            ("abc\x1bEdef", "abc\ndef\n", (1, 3)),
            ("abc\x1bDdef", "abc\n   def\n", (1, 6)),
            // At the bottom row, the screen scrolls.
            ("a\r\nb\r\nc\x1bEd", "b\nc\nd", (2, 1)),
            ("a\r\nb\r\nc\x1bDd", "b\nc\n d", (2, 2)),
            // At the bottom margin, the region scrolls and nothing below it.
            ("\x1b[1;2r\x1b[3Hz\x1b[Ha\r\nb\x1bEc", "b\nc\nz", (1, 1)),
            // A control inside the escape is carried out, and the escape
            // goes on.
            ("abc\x1b\rEdef", "abc\ndef\n", (1, 3)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(3, 10, 0, stream.as_bytes());
            for emu in [whole, bytewise] {
                let s = emu.snapshot();
                assert_eq!(s.text(), text, "{stream:?}");
                assert_eq!(s.cursor(), (cursor.0, cursor.1, true), "{stream:?}");
                assert!(
                    s.unsupported().is_empty(),
                    "{stream:?}: {:?}",
                    s.unsupported()
                );
            }
        }
    }

    #[test]
    fn rep_repeats_the_last_character_drawn() {
        // REP (`CSI n b`), which the xterm-256color terminfo advertises and
        // ncurses uses for runs outside a UTF-8 locale (#578), right after
        // the character it repeats. A DEC Special Graphics line repeats as
        // the line, since the set is still the one invoked.
        let emu = emu_with(b"x\x1b[5bEND");
        let s = emu.snapshot();
        assert_eq!(s.row_text(0), "xxxxxxEND ");
        assert_eq!(s.unsupported(), [] as [&str; 0]);
        let emu = emu_with(b"\x1b(0q\x1b[3b\x1b(B|");
        assert_eq!(
            emu.snapshot().row_text(0),
            "\u{2500}\u{2500}\u{2500}\u{2500}|     "
        );
        let emu = emu_with("\u{6f22}\x1b[2b".as_bytes());
        assert_eq!(emu.snapshot().row_text(0), "\u{6f22}\u{6f22}\u{6f22}    ");
    }

    /// REP repeats what xterm repeats (#756). xterm forgets the character
    /// it would repeat after every byte that leaves its parser in ground
    /// without printing one (`charproc.c` 6484-6485), so REP repeats only
    /// the character printed just before it, and draws it through GL as
    /// invoked now (6159-6172), with no single shift. vt100 repeated the
    /// glyph it drew last, whatever came between: an SGR, a control, a set
    /// switch, another REP. A combining character keeps the one it joins,
    /// as xterm's combining path does (3099-3159); a sub-parameter makes
    /// the sequence no REP to xterm. Whole, split once at every character,
    /// and a character at a time; the attributes in force, the shadow's
    /// included, reach every repeat, and nothing is listed.
    #[test]
    fn rep_repeats_only_the_character_printed_just_before_it() {
        let line = "\u{2500}";
        for (stream, row) in [
            // The issue's table, with xterm's answers.
            ("\x1b(0q\x1b(B\x1b[2b", line.to_owned()),
            ("q\x1b(0\x1b[2b", "q".to_owned()),
            ("\x1b*0\x1bNq\x1b[2b", format!("{line}qq")),
            // Through the set GL invokes now, G1 locked in by SO.
            ("\x1b)0\x0eq\x1b[2b", line.repeat(3)),
            ("\x1b)0\x0eq\x0f\x1b[2b", line.to_owned()),
            // Anything between the character and REP.
            ("x\x1b[31m\x1b[2b", "x".to_owned()),
            ("x\r\x1b[2b", "x".to_owned()),
            ("x\x7f\x1b[2b", "x".to_owned()),
            ("x\x1b[2b\x1b[2b", "xxx".to_owned()),
            ("\x1b[2bx", "x".to_owned()),
            // Bytes inside the REP itself are not between.
            ("x\x1b[\x072b", "xxx".to_owned()),
            ("x\x1b[0b", "xx".to_owned()),
            ("x\x1b[2;9b", "xxx".to_owned()),
            ("x\x1b[2:1b", "x".to_owned()),
            ("e\u{301}\x1b[2b", "e\u{301}ee".to_owned()),
            ("\u{6f22}\x1b[1b", "\u{6f22}\u{6f22}".to_owned()),
            ("\u{FFFD}\x1b[1b", "\u{FFFD}\u{FFFD}".to_owned()),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            for (cut, _) in stream.char_indices().skip(1) {
                let split = emu_fed_in_pieces(stream.as_bytes(), &[cut]);
                assert_eq!(
                    observed(&split),
                    observed(&whole),
                    "{stream:?} cut at {cut}"
                );
            }
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), row, "{stream:?}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        let s = emu_with(b"\x1b[1;5;31mx\x1b[3b").snapshot();
        for col in 0..4 {
            let style = *s.cell(0, col).unwrap().style();
            assert!(
                style.bold && style.blink && style.fg == Color::Indexed(1),
                "column {col}: {style:?}"
            );
        }
    }

    #[test]
    fn the_width_model_is_the_grid_s_own_layout() {
        // `width::columns` predicts how far the grid moves the cursor for a
        // run of text; insert mode, `locate` and the diff all rely on that
        // prediction. Held against vt100 itself, one sample at a time.
        for sample in [
            "abc",
            "\u{6f22}\u{5b57}x",
            "e\u{301}x",
            "\u{644}\u{627}",
            "\u{1f468}\u{200d}\u{1f469}x",
            "\u{26a0}\u{fe0f}x",
            "\u{2714}\u{fe0f}\u{31}\u{fe0f}\u{20e3}x",
            "\u{1f44d}\u{1f3fd}x",
            "a\u{fe0f}b",
            "\u{1f1fa}\u{1f1f8}x",
        ] {
            let emu = emu_with_size(2, 30, sample.as_bytes());
            let (_, col, _) = emu.snapshot().cursor();
            assert_eq!(
                usize::from(col),
                crate::width::columns(sample),
                "{sample:?}"
            );
        }
    }

    #[test]
    fn an_underline_colour_is_one_parameter_not_three_attributes() {
        // vt100 does not model SGR 58 and read `58;5;n` a parameter at a
        // time: `5` blink, then `n` as an attribute — `0` reset the cell, `1`
        // made it bold (#579). crossterm writes exactly this form.
        let emu = emu_with(b"\x1b[1;31mA\x1b[58;5;0mB\x1b[0m \x1b[58;5;1mC\x1b[0m");
        let s = emu.snapshot();
        let style = |col| *s.cell(0, col).unwrap().style();
        for col in [0, 1] {
            assert_eq!(style(col).fg, Color::Indexed(1), "column {col}");
            assert!(style(col).bold, "column {col}");
            assert!(!style(col).blink, "column {col}");
        }
        assert_eq!(style(3), Style::default(), "C asked only for a colour");
        // The truecolour form's arguments are 0, 1 and 7: a reset, bold and
        // reverse if read as attributes.
        let emu = emu_with(b"\x1b[4mx\x1b[58;2;0;1;7my");
        let y = *emu.snapshot().cell(0, 1).unwrap().style();
        assert!(y.underline && !y.bold && !y.reverse && !y.dim, "{y:?}");
        // Still a sequence nobody honoured, so it is still on record, as
        // the application wrote it.
        let shapes: Vec<String> = emu
            .snapshot()
            .unsupported()
            .iter()
            .map(String::from)
            .collect();
        assert_eq!(shapes, ["^[[58;2;0;1;7m"]);
    }

    #[test]
    fn an_sgr_sub_parameter_carries_no_attribute_and_is_on_record() {
        // xterm reads a sub-parameter only on SGR 38 and 48 and skips any
        // other group that has one, and vt100 matches no such group. The
        // shadow read the group's first value, so `9:1` struck the cell
        // through while `unsupported()` said the sequence was dropped
        // (#688).
        for group in ["5:1", "6:1", "8:0", "9:1", "5:6", "9:9:9"] {
            let s = emu_with(format!("\x1b[{group}mX").as_bytes()).snapshot();
            assert_eq!(*s.cell(0, 0).unwrap().style(), Style::default(), "{group}");
            assert_eq!(
                s.unsupported(),
                [format!("^[[{group}m").as_str()],
                "{group}"
            );
        }
        // Nor does one reset: the attribute set before it stays, in a list
        // with a parameter that is carried, too.
        for (seq, shape) in [
            ("\x1b[9m\x1b[29:1mX", "^[[29:1m"),
            ("\x1b[9m\x1b[0:1mX", "^[[0:1m"),
            ("\x1b[9;5:1mX", "^[[9;5:1m"),
        ] {
            let s = emu_with(seq.as_bytes()).snapshot();
            let style = *s.cell(0, 0).unwrap().style();
            assert!(style.strikethrough && !style.blink, "{seq:?}: {style:?}");
            assert_eq!(s.unsupported(), [shape], "{seq:?}");
        }
    }

    /// `unsupported()` lists an SGR as the application wrote it. vt100
    /// reads the SGR the colour normalizer hands it, rewritten where vt100
    /// would misread the application's, and vte hands an empty
    /// sub-parameter on as 0: `58;5;3` was listed as `^[[58:5:3m`, the same
    /// entry as `58:5:3`, the mixed form below as the colon form, and
    /// `58:2::255:0:0` as `^[[58:2:0:255:0:0m`. Whole and split at every
    /// byte, and with a control inside one.
    ///
    /// That is for an SGR with a `:` in it or a colour that is rewritten.
    /// Any other is listed by the numbers vt100 read, as every other
    /// sequence is, and the rustdoc of `Screen::unsupported` says which is
    /// which (#969).
    #[test]
    fn an_sgr_is_listed_as_the_application_wrote_it() {
        let stream = concat!(
            "\x1b[58;5;3mA\x1b[58:5:3mB\x1b[1;58;2;1;2;3;4mC",
            "\x1b[38:2::1:2:3;53mD\x1b[58:2::255:0:0mE\x1b[9::1mF",
            "\x1b[;58;5;1mG\x1b[38;3:1;4mH\x1b[58;5\x07;7mI",
            "\x1b[053:01mJ\x1b[058;05;3mK\x1b[38;7;053mL",
            // By their numbers.
            "\x1b[021mM\x1b[65536mN\x1b[38;05;01;053mO\x1b[;053mP\x1b[020hQ",
        );
        let (whole, bytewise) = whole_and_bytewise(2, 20, 0, stream.as_bytes());
        for emu in [whole, bytewise] {
            assert_eq!(
                emu.snapshot().unsupported(),
                [
                    "^[[58;5;3m",
                    "^[[58:5:3m",
                    "^[[1;58;2;1;2;3;4m",
                    "^[[38:2::1:2:3;53m",
                    "^[[58:2::255:0:0m",
                    "^[[9::1m",
                    "^[[;58;5;1m",
                    "^[[38;3:1;4m",
                    "^[[58;5;7m",
                    "^[[053:01m",
                    "^[[058;05;3m",
                    "^[[38;7;053m",
                    "^[[21m",
                    "^[[65535m",
                    "^[[38;5;1;53m",
                    "^[[;53m",
                    "^[[20h",
                ]
            );
        }
    }

    /// What ncurses's `sgr` writes for blinking and for invisible text,
    /// and the other mixes of the shadow's parameters with vt100's: the
    /// cell shows every attribute, so none is listed (#754). An underline
    /// colour reset beside a blink still is: the blink shows, the reset is
    /// nobody's.
    #[test]
    fn an_sgr_the_two_parsers_honour_between_them_is_not_listed() {
        for (sgr, attribute) in [
            ("\x1b(B\x1b[0;5m", "blink"),
            ("\x1b[0;8m", "conceal"),
            ("\x1b[0;1;5m", "blink"),
            ("\x1b[31;9m", "strikethrough"),
            ("\x1b[38;5;196;5m", "blink"),
        ] {
            let s = emu_with(format!("{sgr}X").as_bytes()).snapshot();
            let style = *s.cell(0, 0).unwrap().style();
            let shown = match attribute {
                "blink" => style.blink,
                "conceal" => style.conceal,
                _ => style.strikethrough,
            };
            assert!(shown, "{sgr:?}: {style:?}");
            assert!(s.unsupported().is_empty(), "{sgr:?}: {:?}", s.unsupported());
        }
        let s = emu_with(b"\x1b[5;59mX").snapshot();
        assert!(s.cell(0, 0).unwrap().style().blink);
        assert_eq!(s.unsupported(), ["^[[5;59m"]);
    }

    /// A query or a mode written with a sub-parameter is one xterm ignores
    /// and the tracker does not read: nothing answers it, nothing names
    /// it, no mode changes — and `unsupported()` now says so, where it
    /// said nothing (#757).
    #[test]
    fn a_query_or_a_mode_with_a_sub_parameter_is_on_record_and_nothing_else() {
        for shape in ["?996:1n", "6:1n", "4:4h", "?1000:1000h"] {
            let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
            let stream = format!("ab\r\x1b[{shape}X");
            let mut off = 0;
            while off < stream.len() {
                let processed = emu.process(&stream.as_bytes()[off..]);
                assert_eq!(processed.stop, None, "{shape}");
                off += processed.consumed;
            }
            let s = emu.snapshot();
            assert_eq!(s.row_text(0).trim_end(), "Xb", "{shape}");
            assert!(!s.insert_mode(), "{shape}");
            assert_eq!(s.mouse_mode(), MouseMode::None, "{shape}");
            assert_eq!(s.unsupported(), [format!("^[[{shape}").as_str()], "{shape}");
        }
    }

    /// A trailing `;` is a parameter to vte, which hands it on as 0, and
    /// none to the tracker, which classifies the query as if it were not
    /// there, as xterm answers it: `CSI 18 ; t` was answered and listed as
    /// `^[[18;0t`, with a 0 the application never wrote, and `CSI > ; q`
    /// named and listed (#763). A query is never listed, whatever shape vte
    /// gives it; an unsupported sequence on either side of one, in the
    /// same read, still is. Whole and split at every byte.
    #[test]
    fn a_query_with_a_trailing_separator_is_not_listed() {
        for (query, stop) in [
            ("\x1b[18;t", "Query(TextAreaSize)"),
            ("\x1b[14;t", "Query(WindowSizePixels)"),
            ("\x1b[>;q", "Query(Unanswerable(\"^[[>;q\"))"),
            ("\x1b[6;n", "Query(CursorPosition { private: false })"),
            // A second parameter written out is ignored as an empty one is
            // (#957), where this one was not answered and not named.
            ("\x1b[18;1t", "Query(TextAreaSize)"),
            ("\x1b[>0;1q", "Query(Unanswerable(\"^[[>0;1q\"))"),
            ("\x1b[?25;1$p", "Query(RequestMode(25))"),
            // Not a CSI at all: what it leaves the record must not hide the
            // sequence after it.
            (
                "\x1b]10;?\x07",
                "Query(OscColor { code: 10, st_terminated: false })",
            ),
        ] {
            let stream = format!("\x1b[20h{query}\x1b[21h");
            for cut in 0..stream.len() {
                let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                let mut stops = Vec::new();
                for piece in [&stream[..cut], &stream[cut..]] {
                    let mut off = 0;
                    while off < piece.len() {
                        let processed = emu.process(&piece.as_bytes()[off..]);
                        stops.extend(processed.stop.map(|stop| format!("{stop:?}")));
                        off += processed.consumed;
                    }
                }
                assert_eq!(stops, [stop], "{query:?} cut at {cut}");
                assert_eq!(
                    emu.snapshot().unsupported(),
                    ["^[[20h", "^[[21h"],
                    "{query:?} cut at {cut}"
                );
            }
        }
        // A window operation that is no report stays listed.
        let s = emu_with(b"\x1b[1;0t").snapshot();
        assert_eq!(s.unsupported(), ["^[[1;0t"]);
    }

    /// vte hands an omitted parameter on as 0, and an entry listed it as a
    /// written `0` whenever it was not the only one: `CSI 22 ; t` was
    /// `^[[22;0t` (#827). An entry shows what the application wrote. Whole
    /// and split at every byte, behind a sequence vt100 carries out with an
    /// omitted parameter of its own, which must lend the next entry
    /// nothing.
    #[test]
    fn an_omitted_parameter_is_listed_as_written() {
        for (sequence, shape) in [
            ("\x1b[22;t", "^[[22;t"),
            ("\x1b[;5h", "^[[;5h"),
            ("\x1b[20;h", "^[[20;h"),
            ("\x1b[?;12h", "^[[?;12h"),
            ("\x1b[1;;2;59m", "^[[1;;2;59m"),
            ("\x1b[;2 @", "^[[;2 @"),
            // Written out, a 0 is listed.
            ("\x1b[22;0t", "^[[22;0t"),
            ("\x1b[0;5h", "^[[0;5h"),
        ] {
            let stream = format!("\x1b[;3H{sequence}\x1b[1;h");
            for cut in 0..stream.len() {
                let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                for piece in [&stream[..cut], &stream[cut..]] {
                    feed_all(&mut emu, piece.as_bytes());
                }
                let s = emu.snapshot();
                assert_eq!(
                    s.unsupported(),
                    [shape, "^[[1;h"],
                    "{sequence:?} cut at {cut}"
                );
                assert_eq!(s.cursor(), (0, 2, true), "{sequence:?} cut at {cut}");
            }
        }
    }

    /// vt100 reports a CSI whose first intermediate is `SP` without it, all
    /// but DECSCUSR, which it carries out: SL (`CSI 2 SP @`) was listed as
    /// `^[[2@`, ICH, which the grid does have, SR as `^[[2A`, CUU, DECSWBV as
    /// `^[[2t`, and `CSI 1 SP c` not at all, as if it were DA1 (#764). Each
    /// is listed in its own shape and changes nothing on the grid — not
    /// the ICH it was listed as. Whole and split at every byte.
    #[test]
    fn a_csi_with_a_space_intermediate_is_listed_with_it() {
        for (sequence, shape) in [
            ("\x1b[2 @", "^[[2 @"),
            ("\x1b[2 A", "^[[2 A"),
            ("\x1b[2 t", "^[[2 t"),
            ("\x1b[1 c", "^[[1 c"),
            ("\x1b[ @", "^[[ @"),
            ("\x1b[3 !p", "^[[3 !p"),
            // `$` first: vt100 reports it whole, and it is no DECSCUSR.
            ("\x1b[2$ q", "^[[2$ q"),
        ] {
            let stream = format!("ab\r{sequence}X");
            for cut in 0..stream.len() {
                let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                for piece in [&stream[..cut], &stream[cut..]] {
                    let mut off = 0;
                    while off < piece.len() {
                        let processed = emu.process(&piece.as_bytes()[off..]);
                        assert_eq!(processed.stop, None, "{sequence:?} cut at {cut}");
                        off += processed.consumed;
                    }
                }
                let s = emu.snapshot();
                assert_eq!(s.unsupported(), [shape], "{sequence:?} cut at {cut}");
                assert_eq!(s.text(), "Xb\n\n\n", "{sequence:?} cut at {cut}");
                assert_eq!(
                    s.cursor_shape(),
                    crate::CursorShape::Default,
                    "{sequence:?} cut at {cut}"
                );
            }
        }
        // DECSCUSR is the tracker's, as before, an undefined style
        // included, which xterm ignores too.
        let s = emu_with(b"\x1b[4 q\x1b[7 q").snapshot();
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        assert_eq!(s.cursor_shape(), crate::CursorShape::Underline);
        // A digit after the `SP` makes vte ignore the sequence, which no
        // callback then reports; the next one keeps its own shape.
        let s = emu_with(b"\x1b[ 1@\x1b[20h").snapshot();
        assert_eq!(s.unsupported(), ["^[[20h"]);
    }

    /// An intermediate makes another sequence of a private one: xterm's
    /// `dec_table` sends `CSI ? 1049 SP` to `CASE_CSI_IGNORE`, and `CSI ?
    /// 1049 $` to a table where only DECRQM's `p` does anything. vt100
    /// goes by the first intermediate, the `?`, so it switched screens at
    /// both, where the tracker, which reads the whole sequence, saw no
    /// switch, and neither was listed (#958). Each leaves the screen, the
    /// cursor and the history as they were, and is listed as it was
    /// written, whole and split at every byte.
    #[test]
    fn a_private_mode_or_erase_with_an_intermediate_is_not_carried_out() {
        let lines = "a\r\nb\r\nc\r\nd";
        for (sequence, shape) in [
            ("\x1b[?1049$h", "^[[?1049$h"),
            ("\x1b[?1049 h", "^[[?1049 h"),
            ("\x1b[?25$l", "^[[?25$l"),
            ("\x1b[?3 J", "^[[?3 J"),
            // Beside the reported ones: the other erase, lists, an
            // intermediate the tracker has no use for, and two of them, of
            // which vte keeps one beside the `?`.
            ("\x1b[?2$J", "^[[?2$J"),
            ("\x1b[?2!K", "^[[?2!K"),
            ("\x1b[?1000;2004 h", "^[[?1000;2004 h"),
            ("\x1b[?47;25\"l", "^[[?47;25\"l"),
            ("\x1b[?6 $h", "^[[?6 h"),
        ] {
            let stream = format!("{lines}{sequence}e");
            let plain = {
                let mut emu =
                    Vt100Emulator::new(3, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
                feed_all(&mut emu, format!("{lines}e").as_bytes());
                emu.snapshot()
            };
            assert_eq!(plain.scrollback_text(), "a");
            for cut in 0..stream.len() {
                let mut emu =
                    Vt100Emulator::new(3, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
                feed_all(&mut emu, &stream.as_bytes()[..cut]);
                feed_all(&mut emu, &stream.as_bytes()[cut..]);
                let s = emu.snapshot();
                assert_eq!(s.text(), plain.text(), "{sequence:?} cut at {cut}");
                assert_eq!(s.cursor(), plain.cursor(), "{sequence:?} cut at {cut}");
                assert_eq!(s.scrollback_text(), "a", "{sequence:?} cut at {cut}");
                assert!(!s.alternate_screen(), "{sequence:?} cut at {cut}");
                assert!(!s.bracketed_paste(), "{sequence:?} cut at {cut}");
                assert_eq!(
                    s.mouse_mode(),
                    crate::MouseMode::None,
                    "{sequence:?} cut at {cut}"
                );
                assert_eq!(s.unsupported(), [shape], "{sequence:?} cut at {cut}");
            }
        }
        // The plain forms are carried out as before, and a parameter after
        // the intermediate still makes the sequence one vte ignores.
        let s = emu_with(b"\x1b[?1049h\x1b[?25l\x1b[?25$1h").snapshot();
        assert!(s.alternate_screen());
        assert_eq!(s.cursor(), (0, 0, false));
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    }

    /// Three sequences termlens does not carry out were listed nowhere
    /// (#804). DA1, DA2 or DA3 with a first parameter other than 0, which
    /// xterm does not answer either (charproc.c 4098), and TBC other than 0
    /// or 3, which it ignores (4301): the arms took every parameter for the
    /// tracker's. And DECSCUSR with a sub-parameter, which xterm does not
    /// take (it reads sub-parameters only on SGR and XTMODKEYS) and vt100
    /// carries out by its first value with no callback at all: the cursor
    /// shape, which is the tracker's, stays, and the sequence is listed in
    /// its own shape. Whole and split at every byte.
    #[test]
    fn what_termlens_does_not_carry_out_is_listed() {
        for (sequence, shape) in [
            ("\x1b[1c", "^[[1c"),
            ("\x1b[>1c", "^[[>1c"),
            ("\x1b[=1c", "^[[=1c"),
            ("\x1b[1g", "^[[1g"),
            ("\x1b[2:1 q", "^[[2:1 q"),
            ("\x1b[6:9 q", "^[[6:9 q"),
        ] {
            let stream = format!("ab\r{sequence}X");
            for cut in 0..stream.len() {
                let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                for piece in [&stream[..cut], &stream[cut..]] {
                    let mut off = 0;
                    while off < piece.len() {
                        let processed = emu.process(&piece.as_bytes()[off..]);
                        assert_eq!(processed.stop, None, "{sequence:?} cut at {cut}");
                        off += processed.consumed;
                    }
                }
                let s = emu.snapshot();
                assert_eq!(s.unsupported(), [shape], "{sequence:?} cut at {cut}");
                assert_eq!(s.row_text(0).trim_end(), "Xb", "{sequence:?} cut at {cut}");
                assert_eq!(
                    s.cursor_shape(),
                    crate::CursorShape::Default,
                    "{sequence:?}"
                );
            }
        }
        // Their plain and their 0 and 3 forms are carried out, and not listed.
        let s = emu_with(b"\x1b[c\x1b[0c\x1b[>0c\x1b[0g\x1b[3g\x1b[2 q").snapshot();
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        assert_eq!(s.cursor_shape(), crate::CursorShape::Block);
        // DECSCUSR by its first parameter, whatever follows, as xterm reads
        // it (`GetParam(0)`, #957).
        let s = emu_with(b"\x1b[2;1 q").snapshot();
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        assert_eq!(s.cursor_shape(), crate::CursorShape::Block);
        assert_eq!(s.cursor_blink(), Some(false));
    }

    #[test]
    fn insert_mode_reserves_the_columns_the_grid_gives_the_run() {
        // The reservation was the run's string width, and the grid lays a
        // ZWJ family out as two wide cells and lam-alef as two letters:
        // the difference was overwritten instead of pushed right (#580).
        for (run, expected) in [
            (
                "\u{1f468}\u{200d}\u{1f469}",
                "\u{1f468}\u{200d}\u{1f469}ABCDEF",
            ),
            ("\u{644}\u{627}", "\u{644}\u{627}ABCDEFGH"),
            ("\u{26a0}\u{fe0f}", "\u{26a0}\u{fe0f}ABCDEFGH"),
        ] {
            let stream = format!("ABCDEFGHIJ\r\x1b[4h{run}");
            let emu = emu_with_size(2, 10, stream.as_bytes());
            assert_eq!(emu.snapshot().row_text(0), expected, "{run:?}");
        }
    }

    #[test]
    fn locate_reports_the_column_the_grid_gave_a_history_row() {
        // History is text; `locate` turns the text before a match into a
        // column, and a column `scrollback_cell` can be asked about must be
        // the grid's (#580).
        let mut emu = Vt100Emulator::new(2, 20, 100, crate::graphics::DEFAULT_CAPTURE, true);
        feed_all(
            &mut emu,
            "\u{1f468}\u{200d}\u{1f469} SECRET\r\nb\r\nc\r\n".as_bytes(),
        );
        let s = emu.snapshot();
        assert_eq!(
            s.locate("SECRET"),
            Some(crate::screen::Location::History { row: 0, col: 5 })
        );
        assert_eq!(s.scrollback_cell(0, 5).map(Cell::contents), Some("S"));
    }

    /// Every part of a row is found at the same column on the screen and in
    /// the history (#965), or in neither: one that begins with a mark, or
    /// ends before one, is no whole character (#983).
    #[test]
    fn locate_gives_a_history_row_the_columns_find_gave_it_on_screen() {
        use crate::screen::Location;
        for line in [
            "cafx\u{301} one",
            // Two marks on one cell, on a wide character, on a blank.
            "ax\u{301}\u{302}\u{301}b",
            "\u{6771}\u{301}\u{4eac}\u{301}x",
            "a \u{301}b",
            // The selector that widens its cell, and a joiner.
            "\u{2764}\u{fe0f} a\u{fe0f}b",
            "\u{1f468}\u{200d}\u{1f469} b",
            "plain text",
        ] {
            let mut emu = Vt100Emulator::new(2, 20, 9, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, line.as_bytes());
            let shown = emu.snapshot();
            feed_all(&mut emu, b"\r\n\r\n");
            let gone = emu.snapshot();
            assert_eq!(gone.scrollback_text(), line);
            let bounds: Vec<usize> = (0..=line.len())
                .filter(|&at| line.is_char_boundary(at))
                .collect();
            for (n, &start) in bounds.iter().enumerate() {
                for &end in &bounds[n + 1..] {
                    let needle = &line[start..end];
                    assert_eq!(
                        gone.locate(needle),
                        shown.find(needle).map(|(row, col)| Location::History {
                            row: usize::from(row),
                            col
                        }),
                        "{needle:?} in {line:?}"
                    );
                }
            }
        }
        let mut emu = Vt100Emulator::new(2, 12, 9, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, "cafx\u{301} one\r\nb\r\n".as_bytes());
        let s = emu.snapshot();
        assert_eq!(s.locate("\u{301} one"), None);
        assert_eq!(
            s.locate("x\u{301} one"),
            Some(Location::History { row: 0, col: 3 })
        );
    }

    #[test]
    fn a_selector_widened_emoji_survives_the_text_format() {
        // The grid gives `⚠️` two columns; the saved text reads back with
        // the same cells, so `find` agrees before and after (#580).
        let emu = emu_with_size(2, 10, "\u{26a0}\u{fe0f}X \u{2714}\u{fe0f}Y".as_bytes());
        let live = emu.snapshot();
        let back = Screen::parse(&live.to_string()).unwrap();
        for col in 0..10 {
            assert_eq!(back.cell(0, col), live.cell(0, col), "column {col}");
        }
        assert_eq!(live.find("Y"), Some((0, 6)));
        assert_eq!(back.find("Y"), Some((0, 6)));
    }

    /// An emulator simulating `support`, cells 10x20 pixels, fed `bytes`.
    fn graphics_emu(support: Graphics, rows: u16, cols: u16, bytes: &[u8]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(rows, cols, 100, crate::graphics::DEFAULT_CAPTURE, false);
        emu.declare_graphics(support, Some((10, 20)));
        feed_all(&mut emu, bytes);
        emu
    }

    /// Where `X` landed.
    fn x_at(emu: &Vt100Emulator) -> Option<(u16, u16)> {
        emu.snapshot().find("X")
    }

    #[test]
    fn a_kitty_placement_moves_the_cursor_to_its_last_row_one_column_past_it() {
        // kitty moves the cursor right by the columns and down by the rows
        // less one (#588); `at` stays the top-left corner.
        let placed = b"\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2;ESIz\x1b\\X";
        let emu = graphics_emu(Graphics::Kitty, 6, 10, placed);
        assert_eq!(x_at(&emu), Some((1, 3)));
        assert_eq!(emu.snapshot().graphics().payloads()[0].at(), (0, 0));
        // A terminal without the protocol ignores the escape: nothing moves.
        for support in [Graphics::None, Graphics::Sixel] {
            assert_eq!(
                x_at(&graphics_emu(support, 6, 10, placed)),
                Some((0, 0)),
                "{support:?}"
            );
        }
        // Asked not to (`C=1`), or only transmitted: no move either. A
        // transmission naming no action is `a=t`.
        for escape in [
            &b"\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2,C=1;ESIz\x1b\\X"[..],
            b"\x1b_Gf=24,s=1,v=1,c=3,r=2;ESIz\x1b\\X",
        ] {
            assert_eq!(
                x_at(&graphics_emu(Graphics::Kitty, 6, 10, escape)),
                Some((0, 0))
            );
        }
    }

    /// [`graphics_emu`] fed one byte at a time, and [`observed`] of both
    /// feeds checked equal: no kitty escape may read differently for where
    /// the PTY split it.
    fn graphics_emu_bytewise(
        support: Graphics,
        rows: u16,
        cols: u16,
        bytes: &[u8],
    ) -> Vt100Emulator {
        let whole = graphics_emu(support, rows, cols, bytes);
        let mut bytewise =
            Vt100Emulator::new(rows, cols, 100, crate::graphics::DEFAULT_CAPTURE, false);
        bytewise.declare_graphics(support, Some((10, 20)));
        for &byte in bytes {
            feed_all(&mut bytewise, &[byte]);
        }
        assert_eq!(
            observed(&whole),
            observed(&bytewise),
            "{}",
            String::from_utf8_lossy(bytes)
        );
        assert_eq!(
            whole.snapshot().graphics().total(),
            bytewise.snapshot().graphics().total()
        );
        whole
    }

    /// A control block that repeats a key is read with the key's last
    /// value, as kitty's `parse_graphics_code` stores each value over the
    /// last (#843): the action, the size in cells, and whether the escape is
    /// a query at all. The first value was read.
    #[test]
    fn a_repeated_kitty_key_takes_its_last_value() {
        for (control, images, x) in [
            ("a=t,f=24,s=1,v=1,c=3,r=2,a=T", 1, (1, 3)),
            ("a=T,f=24,s=1,v=1,c=3,r=2,c=5", 1, (1, 5)),
            ("a=q,i=31,f=24,s=1,v=1,c=3,r=2,a=T", 1, (1, 3)),
            ("a=T,f=24,s=1,v=1,c=3,r=2,a=q,i=31", 0, (0, 0)),
            ("a=T,f=24,s=1,v=1,c=3,r=2,C=0,C=1", 1, (0, 0)),
        ] {
            let wire = format!("\x1b_G{control};AAAA\x1b\\X");
            let emu = graphics_emu_bytewise(Graphics::Kitty, 5, 20, wire.as_bytes());
            assert_eq!(x_at(&emu), Some(x), "{control}");
            assert_eq!(emu.snapshot().graphics().total(), images, "{control}");
        }
    }

    /// An escape kitty's parser refuses is no command (#841): no image,
    /// and the cursor stays, whole or a byte at a time. Each was placed.
    #[test]
    fn a_kitty_escape_kittys_parser_refuses_moves_nothing() {
        for control in [
            "a=T,f=24,s=1,v=1,c=3,r=2,",
            "a=T,f=24,s=1,v=1,c=3,r=2,W=5",
            "a=T,f=24,s=1,v=1,c=3,r=2,o=x",
            "a=T,f=24,s=1,v=1,c=3,r=2,X=-1",
            "a=T,f=24,s=1,v=1,c=3,r=2,i=4294967296",
            "a=T,f=24,s=20000,v=1,c=3,r=2",
            "a=T,f=24,s=1,v=1,c=3,r=2,e=T",
            // The parser takes these two, and the loader refuses them (#940).
            "a=T,f=24,c=3,r=2",
            "a=T,f=99,s=1,v=1,c=3,r=2",
        ] {
            let wire = format!("\x1b_G{control};AAAA\x1b\\X");
            let emu = graphics_emu_bytewise(Graphics::Kitty, 5, 20, wire.as_bytes());
            assert_eq!(x_at(&emu), Some((0, 0)), "{control}");
            assert_eq!(emu.snapshot().graphics().total(), 0, "{control}");
        }
    }

    /// A bounded random check of kitty control blocks, valid and not, mixed
    /// with text, CR/LF and SGR: every stream reads the same whole as a
    /// byte at a time (#841, #843). Ignored for its run time; run it with
    /// `--ignored` after a change to the kitty parsing.
    #[test]
    #[ignore = "a random-stream sweep, run by hand"]
    fn kitty_control_blocks_read_the_same_whole_and_bytewise() {
        const PIECES: &[&str] = &[
            "a=T",
            "a=t",
            "a=q",
            "a=p",
            "a=d",
            "a=x",
            "a=",
            "i=1",
            "i=31",
            "i=4294967296",
            "I=7",
            "f=24",
            "f=32",
            "s=1",
            "v=1",
            "s=20000",
            "c=3",
            "r=2",
            "c=",
            "C=1",
            "X=-1",
            "z=-1",
            "m=1",
            "m=0",
            "q=1",
            "q=2",
            "e=T",
            "W=5",
            "o=z",
            "o=x",
            "t=d",
            "t=f",
            "d=I",
            "d=b",
            "p=1",
            "U=1",
        ];
        const FILLER: &[&str] = &["X", "ab", "\r\n", "\n", "\x1b[1m", "\x1b[0m", "\x1b[31;4m"];
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |bound: usize| {
            // xorshift64*: deterministic, so a failure reproduces.
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % bound
        };
        for _ in 0..4000 {
            let mut wire = String::new();
            for _ in 0..1 + next(4) {
                wire.push_str(FILLER[next(FILLER.len())]);
                let keys: Vec<&str> = (0..next(6)).map(|_| PIECES[next(PIECES.len())]).collect();
                let mut control = keys.join(",");
                if next(5) == 0 {
                    control.push(',');
                }
                wire.push_str("\x1b_G");
                wire.push_str(&control);
                if next(4) != 0 {
                    wire.push_str(";AAAA");
                }
                wire.push_str("\x1b\\");
            }
            wire.push('X');
            graphics_emu_bytewise(Graphics::Kitty, 5, 20, wire.as_bytes());
        }
    }

    #[test]
    fn a_kitty_placement_wraps_and_scrolls_as_kitty_does() {
        // Past the right edge: the start of the next row.
        let emu = graphics_emu(
            Graphics::Kitty,
            6,
            10,
            b"\x1b[1;9H\x1b_Ga=T,f=24,s=1,v=1,c=3,r=1;ESIz\x1b\\X",
        );
        assert_eq!(x_at(&emu), Some((1, 0)));
        // Below the bottom margin: the screen scrolls, the rows pushed out
        // go to history, and the cursor ends on the last row.
        let emu = graphics_emu(
            Graphics::Kitty,
            4,
            10,
            b"top\r\n\r\n\r\n\x1b_Ga=T,f=24,s=1,v=1,c=2,r=3;ESIz\x1b\\X",
        );
        let screen = emu.snapshot();
        assert_eq!(screen.find("X"), Some((3, 2)));
        assert_eq!(screen.scrollback_text(), "top\n");
    }

    /// A placement past the bottom of a scroll region leaves the cursor
    /// where kitty 0.49.2 leaves it (#697): on the image's last row, below
    /// the margin, clamped to the screen, with the region scrolled by as
    /// many rows as that is past the margin. Line feeds stopped on the
    /// margin. The protocol leaves the position "undefined, and up to
    /// implementations". 20 rows of 24 columns, `X` placed after a 2-column
    /// image, so it lands one column past the image's last row.
    #[test]
    fn a_kitty_placement_past_a_scroll_region_leaves_the_cursor_where_kitty_does() {
        let place = |setup: &str, rows: u32| {
            let wire = format!("{setup}\x1b_Ga=T,f=24,s=1,v=1,c=2,r={rows};AAAA\x1b\\X");
            let screen = graphics_emu(Graphics::Kitty, 20, 24, wire.as_bytes()).snapshot();
            (screen.find("X"), screen.find("MARK"), screen.find("LOW"))
        };
        // Region rows 0-9, `MARK` on row 2, `LOW` on row 12 below it.
        let region = "\x1b[1;10r\x1b[3;1HMARK\x1b[13;1HLOW";
        // From row 7, 5 rows: the last is row 11, 2 past the margin. The
        // region scrolls by 2 and the cursor stays on row 11; below the
        // region nothing moves.
        assert_eq!(
            place(&format!("{region}\x1b[8;1H"), 5),
            (Some((11, 2)), Some((0, 0)), Some((12, 0)))
        );
        // Under origin mode too: the last row is outside the region, so
        // kitty clamps to the screen. `CSI 8;1H` is row 7 there as well.
        assert_eq!(
            place(&format!("{region}\x1b[?6h\x1b[8;1H"), 5),
            (Some((11, 2)), Some((0, 0)), Some((12, 0)))
        );
        // Past the screen's bottom: clamped to the last row, the region
        // scrolled by the whole overshoot (row 7 + 14 is 12 past row 9).
        assert_eq!(
            place(&format!("{region}\x1b[8;1H"), 15),
            (Some((19, 2)), None, Some((12, 0)))
        );
        // Inside the region it is as before.
        assert_eq!(
            place(&format!("{region}\x1b[3;1H"), 5),
            (Some((6, 2)), Some((2, 0)), Some((12, 0)))
        );
        // From above a region, as from inside it.
        // Region rows 4-9: from row 1, 12 rows end on row 12, 3 past it.
        let lower = "\x1b[5;10r\x1b[9;1HMARK\x1b[15;1HLOW";
        assert_eq!(
            place(&format!("{lower}\x1b[2;1H"), 12),
            (Some((12, 2)), Some((5, 0)), Some((14, 0)))
        );
        // From below the region, the line feeds' position, which is kitty's
        // too — but the region does not scroll. kitty scrolls it then,
        // which termlens does not copy.
        assert_eq!(
            place(&format!("{region}\x1b[16;1H"), 3),
            (Some((17, 2)), Some((2, 0)), Some((12, 0)))
        );
        // Without a region, the screen scrolls and the cursor is on its
        // last row, as before.
        assert_eq!(
            place("\x1b[3;1HMARK\x1b[13;1HLOW\x1b[18;1H", 5),
            (Some((19, 2)), Some((0, 0)), Some((10, 0)))
        );
    }

    /// A wrap to the next row past the margin, as kitty does it: the last
    /// row is the margin, the cursor wraps to the row below it, and the
    /// region scrolls by one. kitty then clamps the cursor to the screen,
    /// leaving it below the margin — unless origin mode is set, where the
    /// last row was inside the region and the cursor is clamped to it.
    #[test]
    fn a_kitty_placement_that_wraps_past_a_scroll_region_moves_as_kitty_does() {
        let place = |modes: &str| {
            let wire = format!(
                "\x1b[1;10r{modes}\x1b[3;1HMARK\x1b[10;23H\
                 \x1b_Ga=T,f=24,s=1,v=1,c=2,r=1;AAAA\x1b\\X"
            );
            let screen = graphics_emu(Graphics::Kitty, 20, 24, wire.as_bytes()).snapshot();
            (screen.find("X"), screen.find("MARK"))
        };
        assert_eq!(place(""), (Some((10, 0)), Some((1, 0))));
        assert_eq!(place("\x1b[?6h"), (Some((9, 0)), Some((1, 0))));
    }

    /// 24 numbered rows, `L00` to `L23`, on a 20x24 screen with 10x20-pixel
    /// cells; then `region`, the cursor to row 2, `image`, and an `X`.
    fn under_a_tall_image(support: Graphics, region: &str, image: &str) -> Screen {
        let wire = format!("{}{region}\x1b[3;1H{image}X", numbered(24).join("\r\n"));
        graphics_emu(support, 24, 20, wire.as_bytes()).snapshot()
    }

    /// `L00`, `L01`, … for the first `rows` rows.
    fn numbered(rows: usize) -> Vec<String> {
        (0..rows).map(|row| format!("L{row:02}")).collect()
    }

    /// A kitty image taller than the screen scrolls it by as many rows as
    /// its last row is past the bottom margin, and by no more than the
    /// screen is tall, as kitty scrolls it (#765). The cap applied to the
    /// line feeds, the first of which only walk the cursor down to the
    /// margin: from row 2 of 24, a 30-row image scrolled the screen by 3
    /// where kitty scrolls it by 8.
    #[test]
    fn a_kitty_image_taller_than_the_screen_scrolls_it_as_kitty_does() {
        let history = |rows: usize| numbered(rows).join("\n");
        // The cursor goes to row 2 + 29 = 31, and
        // `screen_handle_graphics_command` scrolls by 31 - 23 = 8.
        let image = "\x1b_Ga=T,f=24,s=1,v=1,c=1,r=30;AAAA\x1b\\";
        let screen = under_a_tall_image(Graphics::Kitty, "", image);
        assert_eq!(screen.find("L08"), Some((0, 0)));
        assert_eq!(screen.scrollback_text(), history(8));
        assert_eq!(screen.find("X"), Some((23, 1)));
        // No further than the screen is tall (`MIN(count, lines)` in
        // `screen_scroll`): 100 rows push the whole screen out and nothing
        // more.
        let tall = "\x1b_Ga=T,f=24,s=1,v=1,c=1,r=100;AAAA\x1b\\";
        let screen = under_a_tall_image(Graphics::Kitty, "", tall);
        assert_eq!(screen.scrollback_text(), history(24));
        assert_eq!(screen.find("X"), Some((23, 1)));
        // Counted from the region's bottom margin, not the screen's: rows
        // 0-9, which send their rows to history as the screen does, scroll
        // by 24 as well — ten numbered rows and 14 blank ones — and the rows
        // below the region stay where they were.
        let screen = under_a_tall_image(Graphics::Kitty, "\x1b[1;10r", tall);
        assert_eq!(screen.scrollback_rows(), 24);
        assert!(screen.scrollback_text().starts_with(&history(10)));
        assert_eq!(screen.find("L10"), Some((10, 0)));
        assert_eq!(screen.find("X"), Some((23, 1)));
    }

    /// The same for a sixel, as xterm scrolls it (#765, #929): 600 px is 30
    /// rows of 20 px, and so is what its last `-` ends, 594 px. That `-`
    /// scrolls until row 2 + 30 is row 23, 9 times, which leaves the image's
    /// last row, where the text goes on, a row above the bottom one.
    /// termlens scrolled 3 rows, and then 8.
    #[test]
    fn a_sixel_taller_than_the_screen_scrolls_it_as_xterm_does() {
        let sixel = format!("\x1bPq#1;2;100;0;0#1~{}\x1b\\", "-~".repeat(99));
        let screen = under_a_tall_image(Graphics::Sixel, "", &sixel);
        assert_eq!(screen.find("L09"), Some((0, 0)));
        assert_eq!(screen.scrollback_text(), numbered(9).join("\n"));
        assert_eq!(screen.find("X"), Some((22, 0)));
    }

    /// How far xterm scrolls for a sixel that reaches the bottom margin, and
    /// the row the text goes on from (#929): at each `-` it makes room for
    /// one text row more than the image covers by then (`parse_sixel_char`),
    /// and at the end for the image's last (`finished_parsing`). termlens
    /// knew only the second rule. Ten numbered rows with 20-px cells.
    #[test]
    fn a_sixel_at_the_bottom_margin_scrolls_it_as_xterm_does() {
        const BOTTOM: &str = "\x1b[10;1H";
        const BELOW: &str = "\x1b[1;6r\x1b[9;1H";
        let bands = |count: usize| vec!["~"; count].join("-");
        for (place, image, scrolled, top, row) in [
            // From the bottom row: 6, 12, 24, 60 and 120 pixels.
            (BOTTOM, bands(1), 0, "L00", 9),
            (BOTTOM, bands(2), 1, "L01", 8),
            (BOTTOM, bands(4), 1, "L01", 9),
            (BOTTOM, bands(10), 3, "L03", 8),
            (BOTTOM, bands(20), 6, "L06", 8),
            // A last `-` makes room as any other, and a declared height
            // makes none before the end.
            (BOTTOM, bands(1) + "-", 1, "L01", 8),
            (BOTTOM, "\"1;1;1;60~".to_owned(), 2, "L02", 9),
            // From below the scroll region, the region scrolls and the text
            // goes on inside it. termlens scrolled nothing.
            (BELOW, bands(1), 3, "L03", 5),
            (BELOW, bands(10), 6, "", 4),
            // Each `-` scrolls no further than the region is tall.
            ("\x1b[1;2r\x1b[10;1H", bands(2), 8, "", 1),
        ] {
            let wire = format!(
                "{}{place}\x1bP0;1q{image}\x1b\\X",
                numbered(10).join("\r\n")
            );
            let emu = graphics_emu(Graphics::Sixel, 10, 20, wire.as_bytes());
            assert_eq!(x_at(&emu), Some((row, 0)), "{place:?} {image:?}");
            let screen = emu.snapshot();
            assert_eq!(screen.scrollback_rows(), scrolled, "{place:?} {image:?}");
            assert_eq!(screen.row_text(0).trim(), top, "{place:?} {image:?}");
            if place != BOTTOM {
                assert_eq!(screen.row_text(6).trim(), "L06", "below the region");
            }
        }
    }

    /// A sixel stream is read as xterm's `parse_sixel_char`
    /// (`graphics_sixel.c`) reads it, malformed data included, and by the
    /// decode and by what moves the cursor alike (#938, #939, #961). For
    /// each: the size it decodes to, the size it declares, the top left
    /// pixel, and the row the text goes on from.
    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_stream_is_read_as_xterm_reads_it() {
        // Registers 0, 1 and 2 as the VT340 starts them, and 15, which
        // paints until the image selects another.
        const R0: Option<[u8; 4]> = Some([0, 0, 0, 255]);
        const R1: Option<[u8; 4]> = Some([51, 51, 204, 255]);
        const R15: Option<[u8; 4]> = Some([204, 204, 204, 255]);
        for (data, decoded, declared, corner, row) in [
            // A refused definition drops the byte the error is at, here a
            // `;`, and leaves the register it selected as it was.
            ("#1;;50~", (1, 6), None, R1, 0),
            (r#"#1;;"1;1;4;30~"#, (4, 30), Some((4, 30)), R1, 1),
            ("#1;2;;100;0!9~", (9, 6), None, R1, 0),
            ("#1;2;100;0;0;7;8;~~", (2, 6), None, R1, 0),
            // Without a register, everything up to its first digit goes.
            ("#;0~", (1, 6), None, R0, 0),
            ("#~~~", (0, 0), None, None, 0),
            // White space may stand anywhere, inside a number too.
            ("!5 ~", (5, 6), None, R15, 0),
            ("!1\r\n2~", (12, 6), None, R15, 0),
            (r#""1;1;10; 45~"#, (10, 45), Some((10, 45)), R15, 2),
            // A repeat drops what follows it that is no sixel, and a NUL
            // ends one.
            ("!5-~", (1, 6), None, R15, 0),
            ("#1!5#2~", (1, 6), None, R1, 0),
            ("!5\0~", (1, 6), None, R15, 0),
            // A record takes effect at the byte after it, which the end of
            // the string is not.
            ("#1@#1;2;100;0;0", (1, 1), None, R1, 0),
            (r#"@"1;1;10;45"#, (1, 1), None, R15, 0),
            // Raster attributes that are not whole, or come late, or twice.
            (r#""1;1;10~"#, (10, 6), None, R15, 0),
            (r#""1;1;;45~"#, (1, 45), Some((1, 45)), R15, 2),
            (r#"~"1;1;10;45$"#, (10, 45), Some((10, 45)), R15, 2),
            (r#""1;1;3;30"1;1;5;14@"#, (5, 30), Some((5, 30)), R15, 1),
            (r#""1;1;10;45;0;0~~"#, (1, 6), None, R15, 0),
            // A column with no pixel set does not widen the image.
            ("~????", (1, 6), None, R15, 0),
        ] {
            let wire = format!("\x1bP0;1q{data}\x1b\\X");
            let screen = graphics_emu(Graphics::Sixel, 10, 20, wire.as_bytes()).snapshot();
            let seen = screen.graphics();
            let payload = &seen.payloads()[0];
            let image = payload.decode().expect("decodes");
            assert_eq!((image.width(), image.height()), decoded, "{data:?}");
            assert_eq!(payload.size(), declared, "{data:?}");
            assert_eq!(image.pixel(0, 0), corner, "{data:?}");
            assert_eq!(screen.find("X"), Some((row, 0)), "{data:?}");
        }
    }

    #[test]
    fn a_kitty_placement_without_cells_is_sized_from_pixels_and_the_cell_size() {
        // A 20x40 image in 10x20 cells: 2x2. `a=p` of it, by id, later.
        let emu = graphics_emu(
            Graphics::Kitty,
            6,
            10,
            b"\x1b_Ga=t,f=24,s=20,v=40,i=7;ESIz\x1b\\\x1b_Ga=p,i=7\x1b\\X",
        );
        assert_eq!(x_at(&emu), Some((1, 2)));
        // Without a cell size there is nothing to size it by: no move.
        let mut emu = Vt100Emulator::new(6, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
        emu.declare_graphics(Graphics::Kitty, None);
        feed_all(&mut emu, b"\x1b_Ga=T,f=24,s=20,v=40;ESIz\x1b\\X");
        assert_eq!(x_at(&emu), Some((0, 0)));
    }

    /// A PNG is sized by `s=` and `v=` like any other image, though kitty
    /// takes its size from the file and ignores both (`inflate_png`): right
    /// where they match it, and no size at all without them (#968). This
    /// file is 30x60 pixels, 3x3 cells.
    #[test]
    fn a_kitty_png_is_sized_by_its_keys_and_not_by_its_file() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAB4AAAA8AQAAAABZLzcyAAAADUlEQVR42mNg\
                           GAXEAgABLAAB2NTUPgAAAABJRU5ErkJggg==";
        for (keys, at) in [
            ("", (0, 0)),
            (",s=30,v=60", (2, 3)),
            // One side is no size.
            (",s=30", (0, 0)),
            // kitty moves to (2, 3) after this one too.
            (",s=10,v=20", (0, 1)),
            // Pinned in cells, it needs no size.
            (",c=2,r=4", (3, 2)),
        ] {
            let placed = x_after(&format!("\x1b_Ga=T,f=100{keys};{PNG}\x1b\\"));
            assert_eq!(placed, Some(at), "a=T{keys}");
        }
        for (keys, at) in [("", (0, 0)), (",s=30,v=60", (2, 3))] {
            let sent = format!("\x1b_Ga=t,i=7,f=100{keys};{PNG}\x1b\\");
            let placed = x_after(&format!("{sent}\x1b_Ga=p,i=7\x1b\\"));
            assert_eq!(placed, Some(at), "a=p after a=t{keys}");
        }
    }

    #[test]
    fn a_kitty_placement_takes_its_size_from_the_newest_transmission_of_the_id() {
        // An id sent as 20x40 RGB and then again as a PNG: the image kitty
        // holds is the PNG (a retransmission replaces it), whose size the
        // escape does not state — so the placement cannot be sized and the
        // cursor stays, as it does for the PNG alone (#626). It moved by
        // the RGB image's 2x2 cells.
        let emu = graphics_emu(
            Graphics::Kitty,
            6,
            10,
            b"\x1b_Ga=t,f=24,s=20,v=40,i=1;AAAA\x1b\\\x1b_Ga=t,f=100,i=1;iVBORw0KGgo=\x1b\\\
              \x1b_Ga=p,i=1\x1b\\X",
        );
        assert_eq!(x_at(&emu), Some((0, 0)));
        // The other way round, the newest transmission is sized: 2x2.
        let emu = graphics_emu(
            Graphics::Kitty,
            6,
            10,
            b"\x1b_Ga=t,f=100,i=1;iVBORw0KGgo=\x1b\\\x1b_Ga=t,f=24,s=20,v=40,i=1;AAAA\x1b\\\
              \x1b_Ga=p,i=1\x1b\\X",
        );
        assert_eq!(x_at(&emu), Some((1, 2)));
        // A placement is no transmission: a second `a=p` of the same id is
        // sized by the image, not by the first placement, which states none.
        let emu = graphics_emu(
            Graphics::Kitty,
            6,
            10,
            b"\x1b_Ga=t,f=24,s=20,v=40,i=1;AAAA\x1b\\\x1b_Ga=p,i=1\x1b\\\x1b[H\
              \x1b_Ga=p,i=1\x1b\\X",
        );
        assert_eq!(x_at(&emu), Some((1, 2)));
    }

    /// Where `X` lands after `wire`, on a kitty terminal of 6 rows and 10
    /// columns with 10x20-pixel cells.
    fn x_after(wire: &str) -> Option<(u16, u16)> {
        x_at(&graphics_emu(
            Graphics::Kitty,
            6,
            10,
            format!("{wire}X").as_bytes(),
        ))
    }

    /// A placement may name its image by number (`I=`) rather than by id:
    /// "All future commands that refer to images using the image number,
    /// such as creating placements or deleting images, will act on only the
    /// newest image with that number" (the protocol's "Requesting image ids
    /// from the terminal"), which kitty's `handle_put_command` resolves
    /// with `img_by_client_number`. termlens looked for an `i=`, found
    /// none, and never moved the cursor, `c=` and `r=` given or not (#696).
    #[test]
    fn a_kitty_placement_by_image_number_moves_the_cursor() {
        // The three rows of the issue. By id, the control: 2x3 cells.
        assert_eq!(
            x_after("\x1b_Ga=t,i=7,f=24,s=1,v=1;AAAA\x1b\\\x1b_Ga=p,i=7,c=2,r=3\x1b\\"),
            Some((2, 2))
        );
        // The same by number.
        assert_eq!(
            x_after("\x1b_Ga=t,I=7,f=24,s=1,v=1;AAAA\x1b\\\x1b_Ga=p,I=7,c=2,r=3\x1b\\"),
            Some((2, 2))
        );
        // And sized from the transmission: 30x50 px in 10x20 cells is 3x3.
        assert_eq!(
            x_after("\x1b_Ga=t,I=7,f=24,s=30,v=50;AAAA\x1b\\\x1b_Ga=p,I=7\x1b\\"),
            Some((2, 3))
        );
    }

    /// Which image a number names: the newest transmission that carried it
    /// — a transmission by number always creates a new image, "even if an
    /// existing image has the same number" — and no image sent under an id,
    /// as an id names none sent under a number (#696).
    #[test]
    fn a_kitty_image_number_names_the_newest_image_sent_with_it() {
        let big = "\x1b_Ga=t,I=7,f=24,s=30,v=50;AAAA\x1b\\";
        let small = "\x1b_Ga=t,I=7,f=24,s=10,v=20;AAAA\x1b\\";
        let place = "\x1b_Ga=p,I=7\x1b\\";
        assert_eq!(x_after(&format!("{big}{small}{place}")), Some((0, 1)));
        assert_eq!(x_after(&format!("{small}{big}{place}")), Some((2, 3)));
        // The newest even when it declared no size, a PNG for one: there is
        // then nothing to size the placement by, as for an id (#626).
        let png = "\x1b_Ga=t,I=7,f=100;iVBORw0KGgo=\x1b\\";
        assert_eq!(x_after(&format!("{big}{png}{place}")), Some((0, 0)));
        // Another number, or an id of the same value, is another image.
        for other in [
            "\x1b_Ga=t,I=8,f=24,s=30,v=50;AAAA\x1b\\\x1b_Ga=p,I=7\x1b\\",
            "\x1b_Ga=t,i=7,f=24,s=30,v=50;AAAA\x1b\\\x1b_Ga=p,I=7\x1b\\",
            "\x1b_Ga=t,I=7,f=24,s=30,v=50;AAAA\x1b\\\x1b_Ga=p,i=7\x1b\\",
        ] {
            assert_eq!(x_after(other), Some((0, 0)), "{other:?}");
        }
        // The number is read off the first chunk of an upload, like the id.
        assert_eq!(
            x_after(
                "\x1b_Ga=t,I=7,f=24,s=30,v=50,m=1;AAAA\x1b\\\x1b_Gm=0;AAAA\x1b\\\
                 \x1b_Ga=p,I=7\x1b\\"
            ),
            Some((2, 3))
        );
        // `i=0` is no id, as in kitty (`if (g->id) … else if
        // (g->image_number)`), so the number decides.
        assert_eq!(
            x_after(&format!("{big}\x1b_Ga=p,i=0,I=7\x1b\\")),
            Some((2, 3))
        );
    }

    /// A placement that names no image is not one: kitty reports "Put
    /// graphics command without image id or number" and places nothing,
    /// whatever `c=` and `r=` say. Neither is `i=0` or `I=0` a name.
    #[test]
    fn a_kitty_placement_that_names_no_image_does_not_move() {
        let sent = "\x1b_Ga=t,i=7,f=24,s=30,v=50;AAAA\x1b\\";
        for keys in ["a=p,c=2,r=3", "a=p,i=0,c=2,r=3", "a=p,I=0,c=2,r=3", "a=p"] {
            assert_eq!(
                x_after(&format!("{sent}\x1b_G{keys}\x1b\\")),
                Some((0, 0)),
                "{keys}"
            );
        }
    }

    /// A placement of an image for which kitty holds no data shows nothing
    /// ("that could not load its data", `handle_put_command`), so it moves
    /// nothing, `c=` and `r=` given or not (#940). The start of a load is
    /// what lets go of the image that id had, so it holds none while an
    /// upload is open, nor after one that was refused or dropped. The size
    /// limit is checked before, and leaves the older image. Each placement
    /// was sized from the image sent first, 3x2 cells.
    #[test]
    fn a_kitty_placement_of_an_image_without_data_does_not_move() {
        const FIRST: &str = "\x1b_Ga=t,NAME,f=24,s=30,v=40;AAAA\x1b\\";
        const OPEN: &str = "\x1b_Ga=t,NAME,f=24,s=30,v=40,m=1;AAAA\x1b\\";
        const LAST: &str = "\x1b_Gm=0;AAAA\x1b\\";
        const NO_SIZE: &str = "\x1b_Ga=t,NAME,f=24;AAAA\x1b\\";
        const FORMAT: &str = "\x1b_Ga=t,NAME,f=99,s=1,v=1;AAAA\x1b\\";
        const TOO_LARGE: &str = "\x1b_Ga=t,NAME,f=24,s=20000,v=1;AAAA\x1b\\";
        const OTHER: &str = "\x1b_Ga=t,i=8,f=24,s=1,v=1;AAAA\x1b\\";
        const DELETE: &str = "\x1b_Ga=d,d=i,i=8\x1b\\";
        const QUERY: &str = "\x1b_Ga=q,i=31,s=1,v=1;AAAA\x1b\\";
        const MORE: &str = "\x1b_Ga=q,i=31,s=1,v=1,m=1;AAAA\x1b\\";
        let place = |name: &str, sent: &[&str], keys: &str| {
            let wire = format!("{}\x1b_Ga=p,NAME{keys}\x1b\\", sent.concat());
            x_after(&wire.replace("NAME", name))
        };
        let (moved, stays) = (Some((1, 3)), Some((0, 0)));
        for (sent, by_id, by_number) in [
            (&[FIRST][..], moved, moved),
            (&[FIRST, NO_SIZE], stays, stays),
            (&[FIRST, FORMAT], stays, stays),
            (&[FIRST, TOO_LARGE], moved, moved),
            (&[FIRST, OPEN], stays, stays),
            (&[FIRST, OPEN, LAST], moved, moved),
            (&[FIRST, NO_SIZE, FIRST], moved, moved),
            // An upload dropped by a delete, and one whose image a query
            // with `m=1` made kitty remove.
            (&[FIRST, OPEN, DELETE], stays, stays),
            (&[FIRST, OPEN, MORE], stays, moved),
            // One that a query completed.
            (&[FIRST, OPEN, QUERY], moved, moved),
            // The next load of any kind trims an image without data: by
            // number, the one before it is then the newest again.
            (&[FIRST, NO_SIZE, OTHER], stays, moved),
            (&[FIRST, NO_SIZE, QUERY], stays, moved),
        ] {
            assert_eq!(place("i=7", sent, ""), by_id, "{sent:?}");
            assert_eq!(place("I=7", sent, ""), by_number, "{sent:?}");
        }
        // Nor does it where no image came before, `c=` and `r=` given.
        for name in ["i=7", "I=7"] {
            for sent in [NO_SIZE, FORMAT, OPEN] {
                assert_eq!(place(name, &[sent], ",c=2,r=3"), stays, "{name} {sent}");
            }
            assert_eq!(place(name, &[TOO_LARGE], ",c=2,r=3"), Some((2, 2)));
        }
        // Another image is as it was.
        assert_eq!(
            x_after(&format!(
                "{}{}\x1b_Ga=p,i=7\x1b\\",
                FIRST.replace("NAME", "i=7"),
                NO_SIZE.replace("NAME", "i=9")
            )),
            moved
        );
    }

    /// A delete that frees an image makes kitty forget it, and a later
    /// `a=p` of it is refused ("Put command refers to non-existent image",
    /// `handle_put_command` in kitty's `graphics.c`): nothing is placed, so
    /// nothing moves, `c=` and `r=` or not (#672). It was sized from the
    /// image in the payload log. `d=I` frees the image with that id and
    /// `d=R` every id from `x=` to `y=`; the lower-case forms remove only
    /// placements and keep the image ("The uppercase variants will delete
    /// the image data as well", the protocol's "Deleting images").
    #[test]
    fn a_kitty_placement_of_an_image_a_delete_freed_does_not_move() {
        let sent = b"\x1b_Ga=t,f=24,s=20,v=40,i=7;AAAA\x1b\\";
        for (delete, at) in [
            (&b"\x1b_Ga=d,d=I,i=7\x1b\\"[..], (0, 0)),
            (b"\x1b_Ga=d,d=R,x=5,y=9\x1b\\", (0, 0)),
            (b"\x1b_Ga=d,d=i,i=7\x1b\\", (1, 2)),
            (b"\x1b_Ga=d,d=r,x=5,y=9\x1b\\", (1, 2)),
            (b"\x1b_Ga=d,d=I,i=8\x1b\\", (1, 2)),
            (b"\x1b_Ga=d,d=R,x=8,y=9\x1b\\", (1, 2)),
            (b"\x1b_Ga=d\x1b\\", (1, 2)),
        ] {
            let wire = [&sent[..], delete, b"\x1b_Ga=p,i=7\x1b\\X"].concat();
            let emu = graphics_emu(Graphics::Kitty, 6, 10, &wire);
            assert_eq!(x_at(&emu), Some(at), "{}", String::from_utf8_lossy(delete));
        }
        // Refused, the placement has no size to give: `c=` and `r=` do not
        // place what kitty has not got.
        let wire = [
            &sent[..],
            b"\x1b_Ga=d,d=I,i=7\x1b\\\x1b_Ga=p,i=7,c=3,r=2\x1b\\X",
        ]
        .concat();
        assert_eq!(
            x_at(&graphics_emu(Graphics::Kitty, 6, 10, &wire)),
            Some((0, 0))
        );
        // Sent again after the delete, it is an image kitty has: 2x2.
        let wire = [
            &sent[..],
            b"\x1b_Ga=d,d=I,i=7\x1b\\",
            sent,
            b"\x1b_Ga=p,i=7\x1b\\X",
        ]
        .concat();
        assert_eq!(
            x_at(&graphics_emu(Graphics::Kitty, 6, 10, &wire)),
            Some((1, 2))
        );
    }

    /// The delete facts are kept one for one with the payload log, through
    /// its eviction: a log that has evicted its oldest entries still pairs
    /// each delete with itself, so the newest transmission is not taken for
    /// a deleted one (#672).
    #[test]
    fn delete_facts_stay_paired_with_the_payloads_through_eviction() {
        let mut wire = Vec::new();
        for _ in 0..HISTORY + 10 {
            wire.extend_from_slice(b"\x1b_Ga=d,d=I,i=7\x1b\\");
        }
        wire.extend_from_slice(b"\x1b_Ga=t,f=24,s=20,v=40,i=8;AAAA\x1b\\\x1b_Ga=p,i=8\x1b\\X");
        let emu = graphics_emu(Graphics::Kitty, 6, 10, &wire);
        assert_eq!(x_at(&emu), Some((1, 2)));
        assert_eq!(emu.graphics.len(), emu.graphics_named.len());
    }

    /// A placement of an image whose transmission has left the payload log
    /// has no size to be moved by but its own `c=` and `r=`, by which it
    /// moves the cursor, taken to succeed as every placement is. Without
    /// them it does not move. `docs/LIMITATIONS.md` said such a placement
    /// never moved (#769). 30x50 px in 10x20-pixel cells is 3x3.
    #[test]
    fn a_placement_of_an_image_the_log_dropped_moves_only_by_its_cells() {
        let sent = "\x1b_Ga=t,i=5,f=24,s=30,v=50;AAAA\x1b\\";
        let evict = "\x1b_Ga=d,d=i,i=6\x1b\\".repeat(HISTORY + 8);
        assert_eq!(x_after(&format!("{sent}\x1b_Ga=p,i=5\x1b\\")), Some((2, 3)));
        let dropped = format!("{sent}{evict}\x1b_Ga=p,i=5");
        assert_eq!(x_after(&format!("{dropped}\x1b\\")), Some((0, 0)));
        assert_eq!(x_after(&format!("{dropped},c=2,r=3\x1b\\")), Some((2, 2)));
    }

    /// What counts as drawn (#988): a character printed and an image shown,
    /// each once. An upload, a delete and an animation frame show nothing,
    /// nor does a placement whose image has no data yet, or one that
    /// Unicode placeholders show later: those are characters. The count only
    /// grows, past an erase and a reset too.
    #[test]
    fn an_image_counts_as_drawn_where_it_is_shown() {
        let drawn = |wire: &str| graphics_emu(Graphics::Kitty, 6, 10, wire.as_bytes()).drawn();
        const SENT: &str = "\x1b_Ga=t,i=1,f=24,s=1,v=1;AAAA\x1b\\";
        for (wire, count) in [
            ("", 0),
            ("\x1b[2J\x1b[H\x1b[?25l\x1b]0;title\x07\n", 0),
            ("ab", 2),
            ("\x1b_Ga=T,f=24,s=1,v=1,C=1;AAAA\x1b\\", 1),
            ("\x1b_Ga=T,f=24,s=1,v=1,U=1;AAAA\x1b\\", 0),
            // In two parts: one image.
            (
                "\x1b_Ga=T,f=24,s=2,v=1,m=1;AAAA\x1b\\\x1b_Gm=0;AAAA\x1b\\",
                1,
            ),
            ("\x1b_Ga=T,f=24,s=2,v=1,m=1;AAAA\x1b\\", 0),
            (SENT, 0),
            (&format!("{SENT}\x1b_Ga=p,i=1\x1b\\\x1b_Ga=p,i=1\x1b\\"), 2),
            (&format!("{SENT}\x1b_Ga=p,i=1,U=1\x1b\\"), 0),
            (
                &format!("{SENT}\x1b_Ga=d,d=a\x1b\\\x1b_Ga=f,i=1,s=1,v=1;AAAA\x1b\\"),
                0,
            ),
            // Beside an upload that is not complete, which has no data.
            (
                "\x1b_Ga=t,i=1,f=24,s=2,v=1,m=1;AAAA\x1b\\\x1b_Ga=p,i=1\x1b\\",
                0,
            ),
            // Refused for its size, so the placement after it finds nothing.
            (
                "\x1b_Ga=t,i=1,f=24,s=0,v=1;AAAA\x1b\\\x1b_Ga=p,i=1\x1b\\",
                0,
            ),
            ("\x1bPq#0;2;0;0;0#0~\x1b\\", 1),
            ("\x1bPq\x1b\\", 0),
            ("\x1b_Ga=T,f=24,s=1,v=1;AAAA\x1b\\x\x1b[2J\x1bc", 2),
        ] {
            assert_eq!(drawn(wire), count, "{wire:?}");
        }
    }

    /// A query that kitty took as an upload's last chunk completes the
    /// upload, and an `a=T` upload is then placed — `handle_put_command`
    /// runs for it in kitty's `grman_handle_command` — before the query is
    /// answered (#672).
    #[test]
    fn a_query_that_completes_an_upload_places_its_image_first() {
        let mut emu = Vt100Emulator::new(6, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
        emu.declare_graphics(Graphics::Kitty, Some((10, 20)));
        let wire = b"\x1b_Ga=T,f=24,s=1,v=1,c=3,r=2,i=5,m=1;AA\x1b\\\x1b_Ga=q,i=31;AA\x1b\\X";
        let processed = emu.process(wire);
        assert!(
            matches!(processed.stop, Some(Stop::Query(_))),
            "stops for the query: {:?}",
            processed.stop
        );
        feed_all(&mut emu, &wire[processed.consumed..]);
        assert_eq!(x_at(&emu), Some((1, 3)));
        let screen = emu.snapshot();
        let seen = screen.graphics();
        let image = seen.last().expect("the upload's image");
        assert_eq!(
            (image.id(), image.chunks(), image.at()),
            (Some(5), 2, (0, 0))
        );
    }

    /// The rows a sixel image scrolls in are filled with the colours in
    /// force, as xterm's `xtermScroll` fills them (graphics_sixel.c 329
    /// and 855) and as a line feed's scroll is filled (#818): they were
    /// left default. kitty's are left default, as kitty clears them. On
    /// 10x6 with 10x20 cells, a 45-pixel sixel from the bottom row scrolls
    /// two rows in; in a region, the region's bottom row. One of 12 pixels
    /// scrolls in the row under it, which the text does not go on in.
    /// Whole and split at every byte.
    #[test]
    fn the_rows_a_sixel_image_scrolls_in_take_the_colours_in_force() {
        let sixel = "\x1bP0;1q\"1;1;10;45#1~~~~-~~~~\x1b\\X";
        let short = "\x1bP0;1q#1~-~\x1b\\X";
        let kitty = "\x1b_Ga=T,f=24,s=1,v=1,c=1,r=3;AAAA\x1b\\X";
        for (support, image, place, styles) in [
            (
                Graphics::Sixel,
                short,
                "\x1b[6;1H",
                "4: 0 bg=4\n5: 0-9 bg=4",
            ),
            (
                Graphics::Sixel,
                sixel,
                "\x1b[6;1H",
                "4: 0-9 bg=4\n5: 0-9 bg=4",
            ),
            (
                Graphics::Sixel,
                sixel,
                "\x1b[2;4r\x1b[4;1H",
                "2: 0-9 bg=4\n3: 0-9 bg=4",
            ),
            (Graphics::Kitty, kitty, "\x1b[6;1H", "5: 1 bg=4"),
        ] {
            let stream = format!("{place}\x1b[44m{image}\x1b[0m");
            let emu = graphics_emu_bytewise(support, 6, 10, stream.as_bytes());
            let text = emu.snapshot().with_styles().to_string();
            let styles_block = text.split("\n\nstyles:\n").nth(1).unwrap();
            assert_eq!(styles_block.trim_end(), styles, "{support:?} {place:?}");
        }
    }

    #[test]
    fn a_sixel_moves_the_cursor_to_its_last_text_row_and_keeps_the_column() {
        // xterm, sixel scrolling on: 45 px over 20-px cells is three rows,
        // so the cursor goes down two, in the column the image started at.
        let sixel = b"\x1b[1;3H\x1bPq\"1;1;4;45#0;2;100;0;0~~~~-~~~~-~~~~\x1b\\X";
        assert_eq!(
            x_at(&graphics_emu(Graphics::Sixel, 6, 10, sixel)),
            Some((2, 2))
        );
        // An image shorter than a cell stays on its row.
        let short = b"\x1bPq\"1;1;4;6#0;2;100;0;0~~~~\x1b\\X";
        assert_eq!(
            x_at(&graphics_emu(Graphics::Sixel, 6, 10, short)),
            Some((0, 0))
        );
        // kitty ignores sixel, and the default ignores both.
        for support in [Graphics::None, Graphics::Kitty] {
            assert_eq!(
                x_at(&graphics_emu(support, 6, 10, sixel)),
                Some((0, 2)),
                "{support:?}"
            );
        }
    }

    /// The cursor moves past a sixel by its full height whatever the
    /// capture bound kept of it (#635): xterm's height is the larger of the
    /// raster's and the painted one, and both are measured as the stream
    /// arrives. Past the bound the move used to come from whatever was kept
    /// — at bound 0, nothing, so the cursor stayed.
    #[test]
    fn a_sixel_moves_the_cursor_the_same_at_every_capture_bound() {
        // Declared 45 px over 20-px cells: three rows, painted two.
        let declared = b"\x1b[1;2H\x1bPq\"1;1;8;45#0;2;100;0;0!8~-!8~\x1b\\X";
        // Undeclared, five bands painted: 30 px, two rows.
        let painted = b"\x1b[1;2H\x1bPq#0;2;100;0;0~-~-~-~-~\x1b\\X";
        for capture in [crate::graphics::DEFAULT_CAPTURE, 20, 16, 0] {
            for (wire, at, size) in [
                (&declared[..], (2, 1), Some((8, 45))),
                (&painted[..], (1, 1), None),
            ] {
                let mut emu = Vt100Emulator::new(6, 10, 100, capture, false);
                emu.declare_graphics(Graphics::Sixel, Some((10, 20)));
                feed_all(&mut emu, wire);
                assert_eq!(x_at(&emu), Some(at), "capture {capture}");
                let screen = emu.snapshot();
                assert_eq!(
                    screen.graphics().last().and_then(GraphicsPayload::size),
                    size,
                    "capture {capture}"
                );
            }
        }
    }

    /// `u32::MAX` in a placement's `c=`, `r=`, `s=` or `v=` is a number the
    /// program under test may send, and must neither panic the emulator nor
    /// wrap into a small move (#634). Each panicked in a debug build.
    #[test]
    fn a_kitty_placement_of_any_size_moves_the_cursor_without_overflowing() {
        for (keys, at) in [
            // So many rows the screen scrolls through, and so many columns
            // the cursor wraps: the last row's start.
            ("s=1,v=1,c=4294967295", (5, 0)),
            ("s=1,v=1,r=4294967295", (5, 0)),
            // The largest image kitty loads, 10000 pixels a side (#841):
            // 1001 columns, one row, wraps to the next row.
            ("s=10000,v=1,X=5", (1, 0)),
            // One column, 501 rows: to the bottom, one column on.
            ("s=1,v=10000,Y=7", (5, 1)),
            // Past it, kitty refuses the image, which then moves nothing.
            ("s=4294967295,v=1,X=5", (0, 0)),
            ("s=1,v=4294967295,Y=7", (0, 0)),
        ] {
            let wire = format!("\x1b_Ga=T,f=24,{keys};AAAA\x1b\\X");
            let emu = graphics_emu(Graphics::Kitty, 6, 10, wire.as_bytes());
            assert_eq!(x_at(&emu), Some(at), "{keys}");
        }
    }

    /// A snapshot shares the retained history rather than copying an index
    /// of it (#856): two snapshots with no row scrolled between them hold
    /// it in one place, so the thousand frames of a recording over 32,000
    /// rows of history hold one copy, not a thousand. Every snapshot
    /// collected its own, so each wait and each frame cost O(history).
    #[test]
    fn snapshots_share_the_history_rather_than_copy_it() {
        use std::fmt::Write as _;
        let mut emu = Vt100Emulator::new(24, 80, 32_000, crate::graphics::DEFAULT_CAPTURE, false);
        let mut text = String::new();
        for row in 0..32_030 {
            write!(text, "history row {row:08}\r\n").unwrap();
        }
        feed_all(&mut emu, text.as_bytes());
        let first = emu.snapshot();
        assert_eq!(first.scrollback_rows(), 32_000);
        for frame in 0..1000 {
            let wire = format!("\x1b[?2026h\x1b[1;1Hframe {frame:08}\x1b[?2026l");
            feed_all(&mut emu, wire.as_bytes());
            let screen = emu.snapshot();
            assert!(screen.contains(&format!("frame {frame:08}")));
            for row in [0, 31_999] {
                assert!(
                    std::ptr::eq(first.history_slot(row), screen.history_slot(row)),
                    "frame {frame}, history row {row}"
                );
            }
        }
        // A row scrolled in between: a history of its own, sharing every
        // row it has in common with the last.
        feed_all(&mut emu, b"\x1b[24;1H\r\nscrolled");
        let after = emu.snapshot();
        assert_eq!(after.scrollback_rows(), 32_000);
        assert!(std::ptr::eq(
            first.history_slot(1000),
            after.history_slot(999)
        ));
    }

    #[test]
    fn history_rows_keep_the_width_they_were_captured_at() {
        // Documented decision (`Terminal::resize`): history is not reflowed
        // and not discarded. Rows captured before a narrowing resize keep
        // their width; rows captured after it have the new one; both sit in
        // the same history.
        let mut emu = Vt100Emulator::new(2, 10, 100, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, b"0123456789\r\nabcdefghij\r\nnext");
        assert_eq!(emu.snapshot().scrollback_text(), "0123456789");
        emu.set_size(2, 4);
        assert_eq!(
            emu.snapshot().scrollback_text(),
            "0123456789",
            "a captured row keeps its width; narrowing the screen must not \
             retroactively rewrite history"
        );
        // Two more rows at the new width scroll off; the old row is still
        // there, still ten wide, above the four-wide ones.
        feed_all(&mut emu, b"\r\nwxyz\r\nlast");
        let history = emu.snapshot().scrollback_text();
        let rows: Vec<&str> = history.lines().collect();
        assert_eq!(rows[0], "0123456789", "captured at 10 columns: {history}");
        assert!(
            rows[1..].iter().all(|row| row.chars().count() <= 4),
            "captured at 4 columns: {history}"
        );
        assert!(rows.len() >= 3, "{history}");
    }

    #[test]
    fn mouse_tracking_modes_are_reset_until_one_is_enabled() {
        // The state every application is in when it probes at startup.
        // Nothing was collapsed, so "reset" is a fact rather than a guess —
        // and answering it is what lets capability detection succeed.
        let emu = emu_with(b"plain");
        for mode in [9, 1000, 1002, 1003] {
            assert_eq!(emu.mode_state(mode), ModeState::Reset, "mode {mode}");
        }
    }

    #[test]
    fn each_tracking_mode_is_answered_on_its_own_evidence() {
        // crossterm's EnableMouseCapture: three modes in one breath. vt100
        // keeps only the last, and before the tracker held the set (#151)
        // the other two had to be answered "not recognized" — the only
        // honest reply to a question the state could not answer.
        let emu = emu_with(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h");
        for mode in [1000, 1002, 1003] {
            assert_eq!(emu.mode_state(mode), ModeState::Set, "mode {mode}");
        }
        assert_eq!(emu.mode_state(9), ModeState::Reset, "never asked for");
        // The set is what was asked for; the protocol is the one set last.
        let screen = emu.snapshot();
        assert_eq!(screen.mouse_mode(), MouseMode::AnyMotion);
        assert_eq!(
            screen.mouse_modes().iter().collect::<Vec<_>>(),
            [
                MouseMode::PressRelease,
                MouseMode::ButtonMotion,
                MouseMode::AnyMotion
            ]
        );

        // A reset of any member ends reporting, as in xterm, where it sets
        // `MOUSE_OFF`, and with it every member of the set: DECRQM answers
        // each "reset", as xterm's does, until one is set again (#832).
        let emu = emu_with(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1003l");
        for mode in [1000, 1002, 1003] {
            assert_eq!(emu.mode_state(mode), ModeState::Reset, "mode {mode}");
        }
        let screen = emu.snapshot();
        assert_eq!(screen.mouse_mode(), MouseMode::None);
        assert!(screen.mouse_modes().is_empty());

        // A set after the reset is the whole set again.
        let emu = emu_with(b"\x1b[?1003h\x1b[?1000l\x1b[?1002h");
        assert_eq!(emu.mode_state(1003), ModeState::Reset);
        assert_eq!(emu.mode_state(1002), ModeState::Set);
        assert_eq!(
            emu.snapshot().mouse_modes().iter().collect::<Vec<_>>(),
            [MouseMode::ButtonMotion]
        );

        // A list sets every member it names, a reset in a list clears all
        // four, and a hard reset empties the set.
        let emu = emu_with(b"\x1b[?1000;1002;1003h\x1b[?1000;1002l");
        assert!(emu.snapshot().mouse_modes().is_empty());
        assert!(emu_with(b"\x1b[?1003h\x1bc")
            .snapshot()
            .mouse_modes()
            .is_empty());
    }

    #[test]
    fn turning_tracking_off_returns_every_mode_to_reset() {
        let emu = emu_with(b"\x1b[?1002h\x1b[?1002l");
        for mode in [9, 1000, 1002, 1003] {
            assert_eq!(emu.mode_state(mode), ModeState::Reset, "mode {mode}");
        }
    }

    /// A reset of any tracking mode turns reporting off, whichever mode is
    /// in force: xterm's `really_set_mousemode` sets `MOUSE_OFF` on a reset
    /// of 9, 1000, 1002 or 1003 alike, and `Screen::mouse_mode` says so.
    /// vt100 clears its mode only when the reset names the one it holds, so
    /// after `?1002h ?1000l` the input path went on reporting (#693). The
    /// set empties with it, since xterm then holds no tracking mode, and
    /// `DECRQM` reads the set: it reported the mode set while nothing
    /// reported in it (#832).
    #[test]
    fn a_reset_of_another_tracking_mode_turns_reporting_off() {
        for stream in [
            &b"\x1b[?1002h\x1b[?1000l"[..],
            b"\x1b[?9h\x1b[?1000l",
            b"\x1b[?1000h\x1b[?1003h\x1b[?1000l",
            // In a list with a mode that is not a tracking mode.
            b"\x1b[?1003h\x1b[?25;1002l",
            // Highlight tracking, whose reset is a reset as well (#962).
            b"\x1b[?1000h\x1b[?1001l",
            b"\x1b[?1000h\x1b[?1003h\x1b[?1006;1001l",
        ] {
            let emu = emu_with(stream);
            let at = String::from_utf8_lossy(stream).replace('\x1b', "^[");
            assert_eq!(emu.input_modes().mouse, MouseMode::None, "{at}");
            let screen = emu.snapshot();
            assert_eq!(screen.mouse_mode(), MouseMode::None, "{at}");
            assert!(screen.mouse_modes().is_empty(), "{at}");
            assert_eq!(screen.unsupported(), [], "{at}");
            for mode in [9, 1000, 1002, 1003] {
                assert_eq!(emu.mode_state(mode), ModeState::Reset, "{at}: ?{mode}");
            }
        }
        // The last mode set is the one in force, in one list as across
        // sequences, and setting one again after a reset turns it back on.
        for (stream, in_force) in [
            (&b"\x1b[?1003h\x1b[?1000h"[..], MouseMode::PressRelease),
            (b"\x1b[?1003;9h", MouseMode::Press),
            (
                b"\x1b[?1002h\x1b[?1000l\x1b[?1002h",
                MouseMode::ButtonMotion,
            ),
            // A reset naming no tracking mode leaves reporting alone.
            (b"\x1b[?1002h\x1b[?1006l\x1b[?25l", MouseMode::ButtonMotion),
        ] {
            let emu = emu_with(stream);
            let at = String::from_utf8_lossy(stream).replace('\x1b', "^[");
            assert_eq!(emu.input_modes().mouse, in_force, "{at}");
            assert_eq!(emu.snapshot().mouse_mode(), in_force, "{at}");
        }
        // Setting highlight tracking is on record, and so is a list that
        // sets it, since nothing carries that out; the rest of the list is.
        let s = emu_with(b"\x1b[?1000h\x1b[?1001h\x1b[?1001;1002h").snapshot();
        assert_eq!(s.unsupported(), ["^[[?1001h", "^[[?1001;1002h"]);
        assert_eq!(s.mouse_mode(), MouseMode::ButtonMotion);
    }

    #[test]
    fn set_size_resizes_the_grid() {
        let mut emu = emu_with(b"hello");
        emu.set_size(2, 5);
        let screen = emu.snapshot();
        assert_eq!(screen.size(), (5, 2));
        assert_eq!(screen.text(), "hello\n");
    }

    /// What [`x_after_a_resize`] saw at one cut: the position reported once
    /// the tail was in, and where `X` was after each later piece.
    type AfterResize = ((u16, u16), Vec<Option<(u16, u16)>>);

    /// `setup`, then `tail` with a resize from 6 rows to 7 at every cut of
    /// it, so the resize also comes while the stream is inside a sequence,
    /// then each of `after` in turn: the position reported once `tail` is
    /// all in, and where `X` is after each of `after`.
    fn x_after_a_resize(setup: &str, tail: &str, after: &[&str]) -> Vec<AfterResize> {
        (0..=tail.len())
            .map(|cut| {
                let mut emu = Vt100Emulator::new(6, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
                feed_all(&mut emu, setup.as_bytes());
                feed_all(&mut emu, &tail.as_bytes()[..cut]);
                emu.set_size(7, 10);
                feed_all(&mut emu, &tail.as_bytes()[cut..]);
                let at = emu.reported_position();
                let xs = after
                    .iter()
                    .map(|bytes| {
                        feed_all(&mut emu, bytes.as_bytes());
                        emu.snapshot().find("X")
                    })
                    .collect();
                (at, xs)
            })
            .collect()
    }

    /// xterm's `ScreenResize` clears origin mode with the margins
    /// (`resetMargins(xw); UIntClr(*flags, ORIGIN);`, screen.c 2458), and
    /// termlens cleared only the margins, as vt100 does: once the program
    /// set a region again, `CUP 1;1` counted from its top (#826). The
    /// cursor stays where it was, though vt100 homes it when origin mode
    /// is reset.
    #[test]
    fn a_resize_ends_origin_mode_on_both_screens() {
        // Origin mode on, the cursor at row 2, column 4 of the screen; then
        // a new region, and `CUP 1;1`.
        let runs = x_after_a_resize(
            "\x1b[2;5r\x1b[?6h\x1b[2;5H",
            "\x1b[1m",
            &["\x1b[3;5r\x1b[1;1HX"],
        );
        for (cut, (at, xs)) in runs.into_iter().enumerate() {
            assert_eq!(xs, [Some((0, 0))], "cut at {cut}");
            // Inside the SGR, the resize is settled where the SGR ends.
            assert_eq!(at, (2, 4), "cut at {cut}");
        }
        // Set on the alternate screen and on the main one behind it.
        let runs = x_after_a_resize(
            "\x1b[2;5r\x1b[?6h\x1b[?47h\x1b[2;5r\x1b[?6h\x1b[2;5H",
            "\x1b[1m",
            &["\x1b[3;5r\x1b[1;1HX", "\x1b[?47l\x1b[3;5r\x1b[1;2HX"],
        );
        for (cut, (at, xs)) in runs.into_iter().enumerate() {
            assert_eq!(xs, [Some((0, 0)), Some((0, 1))], "cut at {cut}");
            assert_eq!(at, (2, 4), "cut at {cut}");
        }
    }

    /// A 24-column emulator, the width the issue's reproductions use.
    fn wide_emu(bytes: &[u8]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(2, 24, 0, crate::graphics::DEFAULT_CAPTURE, false);
        feed_all(&mut emu, bytes);
        emu
    }

    /// Where the cursor ended up, which is the whole of what a tab does.
    fn cursor_col(bytes: &[u8]) -> u16 {
        wide_emu(bytes).snapshot().cursor().1
    }

    #[test]
    fn a_plain_tab_still_lands_on_the_default_eighth_column() {
        // The rewrite takes `HT` over from vt100 entirely, so the behaviour
        // that was already right has to keep being right.
        let s = wide_emu(b"a\tb").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "a       b", "{s}");
        assert_eq!(s.find("b"), Some((0, 8)));
        assert_eq!(cursor_col(b"\t\t"), 16);
    }

    /// The scope note from the issue, and the one test that proves the two
    /// tab implementations are not disagreeing: `HTS` sets a stop and a
    /// *plain* `\t` — not `CHT` — is what honours it.
    #[test]
    fn a_plain_tab_honours_a_stop_set_by_hts() {
        // Column 4 (`CSI 4 G` is one-based), set a stop, back to column 1.
        let s = wide_emu(b"\x1b[4G\x1bH\x1b[1Ga\tb").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "a  b", "{s}");
        assert_eq!(s.find("b"), Some((0, 3)));
    }

    #[test]
    fn tbc_clears_one_stop_and_csi_3_g_clears_them_all() {
        // Standing on the default stop at column 8 and clearing it sends the
        // next tab on to 16 instead.
        assert_eq!(cursor_col(b"\x1b[9G\x1b[g\x1b[1G\t"), 16);
        assert_eq!(cursor_col(b"\x1b[9G\x1b[0g\x1b[1G\t"), 16);
        // With every stop gone a tab runs to the last column and stays.
        assert_eq!(cursor_col(b"\x1b[3g\t"), 23);
        assert_eq!(cursor_col(b"\x1b[3g\t\t\t"), 23);
    }

    #[test]
    fn cht_and_cbt_move_by_whole_stops() {
        assert_eq!(cursor_col(b"\x1b[2I"), 16);
        assert_eq!(cursor_col(b"\x1b[I"), 8);
        // Back-tab from a stop goes to the one before it. Written without a
        // character in the way, because a character advances the cursor and
        // the back-tab would then return to the stop it was standing on —
        // which is what xterm and alacritty both do, and what the issue's
        // second reproduction reads past.
        assert_eq!(cursor_col(b"\t\t\x1b[1Z"), 8);
        assert_eq!(cursor_col(b"\t\tX\x1b[1Z"), 16);
        assert_eq!(cursor_col(b"\t\t\x1b[2Z"), 0);
        // Nowhere left to go is column 0, not a wrap.
        assert_eq!(cursor_col(b"\x1b[9Z"), 0);
    }

    /// CHT, CBT and TBC read their first parameter and ignore the rest, as
    /// xterm does (`CASE_CHT` and `CASE_CBT` count with `one_if_default(0)`,
    /// charproc.c 3760 and 3751, and `CASE_TBC` reads `GetParam(0)`, 4301).
    /// A second parameter made termlens drop the sequence, and the arm that
    /// takes the three shapes for the tracker's hid it: the cursor stayed,
    /// the stops stayed, and nothing was on record (#802).
    #[test]
    fn a_second_tab_parameter_is_ignored_not_the_sequence() {
        assert_eq!(cursor_col(b"\x1b[1;2I"), 8);
        assert_eq!(cursor_col(b"\x1b[2;5I"), 16);
        assert_eq!(cursor_col(b"\x1b[0;9I"), 8);
        assert_eq!(cursor_col(b"\t\t\x1b[1;2Z"), 8);
        assert_eq!(cursor_col(b"\x1b[9G\x1b[0;1g\x1b[1G\t"), 16);
        assert_eq!(cursor_col(b"\x1b[3;5g\t"), 23);
        let emu = wide_emu(b"\x1b[1;2I\x1b[1;2Z\x1b[3;5g");
        assert!(emu.snapshot().unsupported().is_empty());
    }

    /// Through the grid: `RIS` restores the default stops, and `DECSTR`
    /// keeps the custom one, as xterm's soft reset does (#687).
    #[test]
    fn ris_restores_the_default_stops_and_decstr_keeps_them() {
        for (reset, col) in [(&b"\x1bc"[..], 8), (b"\x1b[!p", 3)] {
            let mut stream = b"\x1b[3g\x1b[4G\x1bH".to_vec();
            stream.extend_from_slice(reset);
            stream.extend_from_slice(b"\x1b[1G\t");
            assert_eq!(cursor_col(&stream), col, "after {reset:?}");
        }
    }

    #[test]
    fn a_resize_extends_the_stops_into_the_new_columns() {
        let mut emu = wide_emu(b"\x1b[4G\x1bH");
        emu.set_size(2, 40);
        // The stop set before the resize is still there …
        feed_all(&mut emu, b"\x1b[1G\t");
        assert_eq!(emu.snapshot().cursor().1, 3);
        // … and the columns the grid did not have get the default pattern.
        feed_all(&mut emu, b"\x1b[25G\t");
        assert_eq!(emu.snapshot().cursor().1, 32);
    }

    /// `HTS` and `TBC` at a pending wrap act on the last column, where
    /// xterm's cursor is (`TabSet` and `TabClear` of `cur_col`, charproc.c
    /// 5456 and 4301). Handed the column past it, they set and cleared
    /// nothing, which showed once the grid was widened: on ten columns,
    /// `abcdefghij` `ESC H` then a resize to twenty put the second tab at
    /// 16, where xterm stops at 9. Either leaves the wrap pending.
    #[test]
    fn hts_and_tbc_at_a_pending_wrap_act_on_the_last_column() {
        let mut emu = emu_with_size(4, 10, b"abcdefghij\x1bH");
        emu.set_size(4, 20);
        feed_all(&mut emu, b"\r\t\t");
        assert_eq!(emu.snapshot().cursor().1, 9);
        for clear in [&b"\x1b[g"[..], b"\x1b[0g"] {
            let mut emu = emu_with_size(4, 9, &[&b"abcdefghi"[..], clear].concat());
            emu.set_size(4, 20);
            feed_all(&mut emu, b"\r\t");
            assert_eq!(emu.snapshot().cursor().1, 16, "{clear:?}");
        }
        for op in [&b"\x1bH"[..], b"\x1b[g", b"\x1b[3g"] {
            let s = emu_with_size(2, 5, &[&b"abcde"[..], op, b"X"].concat()).snapshot();
            assert_eq!(s.text(), "abcde\nX", "{op:?}");
        }
    }

    /// The rewrite is fed to both parsers, so the attribute shadow moves
    /// with the primary grid. `snapshot` debug-asserts they agree, which is
    /// what this drives — a tab inside a styled span is the shape that would
    /// break if only one of them were told.
    #[test]
    fn a_tab_inside_a_styled_span_keeps_the_shadow_in_step() {
        let s = wide_emu(b"\x1b[5m\x1b[4G\x1bH\x1b[1Ga\tb\x1b[0m").snapshot();
        assert_eq!(s.find("b"), Some((0, 3)));
        assert!(s.cell(0, 3).unwrap().style().blink, "{s}");
    }

    /// The text, the cells, the cursor, the wrap flags and the history.
    type Observed = (String, Vec<Cell>, (u16, u16, bool), Vec<bool>, String);

    /// Everything a snapshot shows, as one comparable value.
    fn observed(emu: &Vt100Emulator) -> Observed {
        let s = emu.snapshot();
        let (cols, rows) = s.size();
        let cells = (0..rows)
            .flat_map(|row| (0..cols).map(move |col| (row, col)))
            .map(|(row, col)| s.cell(row, col).unwrap().clone())
            .collect();
        let wrapped = (0..rows).map(|row| s.row_wrapped(row)).collect();
        (s.text(), cells, s.cursor(), wrapped, s.scrollback_text())
    }

    /// `bytes` fed whole, and again one byte at a time: a screen must not
    /// depend on where the PTY split the output.
    fn whole_and_bytewise(
        rows: u16,
        cols: u16,
        scrollback: usize,
        bytes: &[u8],
    ) -> (Vt100Emulator, Vt100Emulator) {
        let mut whole = Vt100Emulator::new(
            rows,
            cols,
            scrollback,
            crate::graphics::DEFAULT_CAPTURE,
            false,
        );
        feed_all(&mut whole, bytes);
        let mut bytewise = Vt100Emulator::new(
            rows,
            cols,
            scrollback,
            crate::graphics::DEFAULT_CAPTURE,
            false,
        );
        // Split on character boundaries only, as the reader's UTF-8
        // sanitizer hands them over.
        let text = std::str::from_utf8(bytes).expect("test streams are UTF-8");
        let mut buf = [0; 4];
        for ch in text.chars() {
            feed_all(&mut bytewise, ch.encode_utf8(&mut buf).as_bytes());
        }
        (whole, bytewise)
    }

    #[test]
    fn a_selector_widened_emoji_at_the_bottom_right_moves_to_the_new_bottom_row() {
        // `⚠` lands in the last column of the bottom row, and its selector
        // widens it to two: it no longer fits, so it moves to the start of
        // the next row, which here is a new one scrolled in. vt100 0.18.1
        // took the cell to move before the scroll and moved a blank one,
        // leaving `⚠️` wide in the last column of the row above — which the
        // next write over it panicked on (#619).
        let status = format!("\x1b[4;1H{:>19}\u{26a0}\u{fe0f}", "warn");
        for styled in [false, true] {
            let mut emu = Vt100Emulator::new(4, 20, 100, crate::graphics::DEFAULT_CAPTURE, styled);
            feed_all(&mut emu, status.as_bytes());
            let s = emu.snapshot();
            assert_eq!(s.row_text(2).trim_end(), format!("{:>19}", "warn"), "{s}");
            assert_eq!(s.row_text(3).trim_end(), "\u{26a0}\u{fe0f}", "{s}");
            assert!(s.cell(3, 0).unwrap().is_wide(), "{s}");
            assert!(s.cell(3, 1).unwrap().is_wide_continuation(), "{s}");
            assert!(!s.cell(2, 19).unwrap().is_wide(), "{s}");
            assert_eq!(s.cursor(), (3, 2, true));
            // The redraw that panicked: one row up, over the whole row.
            feed_all(&mut emu, format!("\x1b[A\r{:<20}", "redrawn").as_bytes());
            let s = emu.snapshot();
            assert_eq!(s.row_text(2).trim_end(), "redrawn", "{s}");
            assert_eq!(s.row_text(3).trim_end(), "\u{26a0}\u{fe0f}", "{s}");
        }
        // Without the redraw, on the issue's 9x5: the row above keeps its
        // nine columns, and the emoji and what follows it are on the new row.
        let emu = emu_with_size(5, 9, "\x1b[5;9H\u{26a0}\u{fe0f}X".as_bytes());
        let s = emu.snapshot();
        assert_eq!(s.row_text(3), " ".repeat(9), "{s}");
        assert_eq!(s.row_text(4).trim_end(), "\u{26a0}\u{fe0f}X", "{s}");
        assert_eq!(s.find("X"), Some((4, 2)), "{s}");
        // Inside a scroll region the rows outside it stay put.
        let emu = emu_with_size(
            5,
            9,
            "\x1b[5;1Hfoot\x1b[2;4r\x1b[4;9H\u{26a0}\u{fe0f}X".as_bytes(),
        );
        let s = emu.snapshot();
        assert_eq!(s.row_text(2), " ".repeat(9), "{s}");
        assert_eq!(s.row_text(3).trim_end(), "\u{26a0}\u{fe0f}X", "{s}");
        assert_eq!(s.row_text(4).trim_end(), "foot", "{s}");
    }

    #[test]
    fn a_selector_in_the_last_column_lays_out_the_same_however_it_is_split() {
        // The bottom-right case and the one a row higher, where vt100 was
        // already right, whole and a character at a time.
        for at in ["\x1b[4;20H", "\x1b[2;20H"] {
            let stream = format!("{at}\u{26a0}\u{fe0f}after\x1b[A\r{:<20}", "over");
            let (whole, bytewise) = whole_and_bytewise(4, 20, 100, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{at:?}");
        }
    }

    #[test]
    fn a_selector_moved_off_the_last_column_lands_where_vt100_puts_it() {
        // Where the row does not scroll vt100 already moved the emoji
        // right, and termlens now moves it itself: the result must be
        // vt100's own, cell for cell, wrap flags and cursor included — over
        // a wide character, too, whose second half the emoji lands on.
        for stream in [
            "\x1b[2;20H\u{26a0}\u{fe0f}X",
            "\x1b[3;1H\u{6f22}bc\x1b[2;1H0123456789012345678\u{2764}\u{fe0f}",
            "\x1b[44m\x1b[1;20Ha\u{301}\u{fe0f}\u{26a0}\x1b[0m\u{fe0f}",
            "\x1b[44m\x1b[2;20H\u{26a0}\x1b[31m\u{fe0f}",
        ] {
            let mut raw = ::vt100::Parser::new(nz(4), nz(20), 0);
            raw.process(stream.as_bytes());
            let emu = emu_with_size(4, 20, stream.as_bytes());
            let ours = emu.parser.screen();
            assert_eq!(ours.contents(), raw.screen().contents(), "{stream:?}");
            assert_eq!(
                ours.cursor_position(),
                raw.screen().cursor_position(),
                "{stream:?}"
            );
            for row in 0..4 {
                assert_eq!(
                    ours.row_wrapped(row),
                    raw.screen().row_wrapped(row),
                    "{stream:?}"
                );
                for col in 0..20 {
                    assert_eq!(
                        ours.cell(row, col),
                        raw.screen().cell(row, col),
                        "{stream:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn insert_mode_lays_out_the_same_however_the_input_is_split() {
        // The issue's two streams on a 2x5 grid (#624), and the shapes
        // around them. A run that reaches the right margin wraps and pushes
        // the next row right, as xterm does, rather than overwriting it.
        for (stream, expected) in [
            ("\x1b[2;1H12345\x1b[1;4H\x1b[4hXYZW", "   XY\nZW123"),
            ("XYZ\x1b[H\x1b[4h\u{26a0}\u{fe0f}", "\u{26a0}\u{fe0f}XYZ\n"),
            // A wide character that does not fit in the last column.
            ("\x1b[2;1H12345\x1b[1;5H\x1b[4h\u{6f22}", "\n\u{6f22}123"),
            // The bottom row: the wrap scrolls, and the new row is blank.
            ("\x1b[2;1H12345\x1b[2;4H\x1b[4hXYZ", "123XY\nZ"),
            // A selector widening the last column's emoji in insert mode.
            (
                "\x1b[2;1H12345\x1b[1;5H\x1b[4h\u{26a0}\u{fe0f}",
                "\n\u{26a0}\u{fe0f}123",
            ),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 5, 0, stream.as_bytes());
            assert_eq!(whole.snapshot().text(), expected, "{stream:?} whole");
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
        }
    }

    #[test]
    fn an_inserted_character_that_wraps_keeps_the_row_marked_wrapped() {
        // The wrap stays vt100's, so the row it leaves is marked as a soft
        // wrap and `logical_text` joins the two — the last column is
        // redrawn in its own attributes to put the cursor back past it,
        // and both parsers keep theirs (blink lives in the shadow).
        let emu = emu_with_size(
            3,
            5,
            b"\x1b[2;1Habcde\x1b[1;1H\x1b[31m123\x1b[5;1m45\x1b[0;32m\x1b[4hXY",
        );
        let s = emu.snapshot();
        // `de` is pushed off the end of its row, as `ICH` pushes it.
        assert_eq!(s.text(), "12345\nXYabc\n", "{s}");
        assert!(s.row_wrapped(0), "{s}");
        assert!(s.logical_text().starts_with("12345XYabc\n"), "{s}");
        let five = *s.cell(0, 4).unwrap().style();
        assert!(
            five.blink && five.bold && five.fg == Color::Indexed(1),
            "{five:?}"
        );
        // The application's own attributes carry on after the redraw.
        let x = *s.cell(1, 0).unwrap().style();
        assert!(!x.blink && !x.bold && x.fg == Color::Indexed(2), "{x:?}");
    }

    #[test]
    fn wide_characters_selectors_and_insert_mode_never_depend_on_the_split() {
        // A seeded sweep over the shapes #619 and #624 came from: emoji with
        // and without selectors, wide and combining characters, insert mode
        // on and off, scroll regions, origin mode and cursor movement, the
        // alternate screen and resets, on small grids where everything
        // reaches a margin. Each stream must neither panic nor lay out —
        // or keep its history — differently fed a character at a time.
        const PIECES: &[&str] = &[
            "a",
            "bc",
            "\u{6f22}",
            "\u{26a0}",
            "\u{fe0f}",
            "\u{26a0}\u{fe0f}",
            "\u{301}",
            "\u{2764}",
            "\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}",
            "\r",
            "\n",
            "\x1b[A",
            "\x1b[B",
            "\x1b[C",
            "\x1b[H",
            "\x1b[4h",
            "\x1b[4l",
            "\x1b[2;3r",
            "\x1b[r",
            "\x1b[?6h",
            "\x1b[?6l",
            "\x1b[K",
            "\x1b[1K",
            "\x1b[@",
            "\x1b[P",
            "\x1b[3;5H",
            "\x1b[1;99H",
            "\x1b[99;1H",
            "\x1b[99;99H",
            "\x1b[5m",
            "\x1b[31;1m",
            "\x1b[0m",
            "\x1b[2b",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?47h",
            "\x1b[?47l",
            "\x1bc",
            // DECSTR's replay reads the cursor to put it back (#687).
            "\x1b[!p",
            "\x1b7",
            "\x1b8",
        ];
        let mut seed: u64 = 0x5eed_0619_0624;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };
        for case in 0..3000 {
            let (rows, cols) = [(2, 5), (3, 4), (4, 7)][case % 3];
            let stream: String = (0..24).map(|_| PIECES[next(PIECES.len())]).collect();
            let (whole, bytewise) = whole_and_bytewise(rows, cols, 10, stream.as_bytes());
            assert_eq!(
                observed(&whole),
                observed(&bytewise),
                "case {case}: {stream:?}"
            );
        }
    }

    /// The character sets `DECSC` saves are kept per screen, as xterm keeps
    /// them (`screen->sc[screen->whichBuf]`), and `1049` saves and restores
    /// them around the alternate screen. A line-drawing set designated by a
    /// full-screen application used to leak out of it onto the main screen,
    /// so `quit` printed after it drew `─┤␋├` (#685).
    #[test]
    fn the_alternate_screens_character_sets_do_not_outlive_1049() {
        let s = emu_with(b"\x1b[?1049h\x1b(0lqk\x1b[?1049l\x1b[Hquit").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "quit", "{s}");
    }

    /// `DECRC` on the main screen restores what `DECSC` saved there, not
    /// what the alternate screen saved last (#685).
    #[test]
    fn a_restore_on_the_main_screen_reads_the_main_screens_slot() {
        // 1049: its own save is the main slot, the alternate screen's
        // `ESC 7` goes to the other one, and the main screen's `ESC 8` reads
        // its own after a designation made since.
        let s = emu_with(b"\x1b[?1049h\x1b(0\x1b7\x1b(B\x1b[?1049l\x1b(0\x1b8q").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "q", "after 1049: {s}");
        // 47 saves nothing itself: the main screen's slot is the `ESC 7`
        // made there before the switch.
        let s = emu_with(b"\x1b7\x1b[?47h\x1b(0\x1b7\x1b[?47l\x1b8q").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "q", "after 47: {s}");
        // And the alternate screen's slot is still its own when it is back.
        let s = emu_with(b"\x1b[?47h\x1b(0\x1b7\x1b(B\x1b[?47l\x1b7\x1b[?47h\x1b8q").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "\u{2500}", "back on 47: {s}");
    }

    /// `CSI s` / `CSI u` without parameters and `?1048h` / `?1048l` are
    /// xterm's other cursor saves, and save the character sets as `DECSC`
    /// does (#685). vt100 moves no cursor for any of them, which
    /// `unsupported()` goes on naming; the sets are termlens's own.
    #[test]
    fn scosc_and_1048_save_and_restore_the_character_sets() {
        for (save, restore) in [("\x1b[s", "\x1b[u"), ("\x1b[?1048h", "\x1b[?1048l")] {
            let stream = format!("\x1b(0{save}\x1b(B{restore}qqq");
            let s = emu_with(stream.as_bytes()).snapshot();
            assert_eq!(
                s.row_text(0).trim_end(),
                "\u{2500}".repeat(3),
                "{save:?}: {s}"
            );
        }
        // With a parameter `CSI u` is not a restore (kitty's keyboard
        // protocol owns the shapes around it), and neither is `CSI s`.
        let s = emu_with(b"\x1b(0\x1b[1s\x1b(B\x1b[1uq").snapshot();
        assert_eq!(s.row_text(0).trim_end(), "q", "{s}");
    }

    /// `DECSTR` keeps what xterm's soft reset keeps: mouse tracking, the
    /// mouse encoding, focus reporting, bracketed paste and the tab stops
    /// all survive it, since xterm resets them only on `RIS` (#687).
    #[test]
    fn a_soft_reset_keeps_the_modes_xterm_keeps() {
        let emu = emu_with(b"\x1b[?1000h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[!p");
        let modes = emu.input_modes();
        assert_eq!(modes.mouse, MouseMode::PressRelease);
        assert_eq!(modes.mouse_encoding, MouseEncoding::Sgr);
        assert!(modes.focus_events);
        assert!(modes.bracketed_paste);
        for mode in [1000, 1006, 1004, 2004] {
            assert_eq!(emu.mode_state(mode), ModeState::Set, "?{mode}");
        }
        assert_eq!(emu.snapshot().mouse_mode(), MouseMode::PressRelease);
        // A custom tab stop survives too.
        assert_eq!(cursor_col(b"\x1b[3g\x1b[4G\x1bH\x1b[!p\x1b[1G\t"), 3);
    }

    /// DECRQM reports origin mode from the screen on display, which keeps
    /// its own in vt100, and the ANSI form reports insert mode; both were
    /// "not recognized" or unanswered (#830).
    #[test]
    fn decrqm_reports_origin_mode_across_screens_and_insert_mode() {
        let mut emu = emu_with(b"\x1b[?6h\x1b[4h");
        assert_eq!(emu.mode_state(6), ModeState::Set);
        assert_eq!(emu.ansi_mode_state(4), ModeState::Set);
        assert_eq!(emu.ansi_mode_state(20), ModeState::Reset);
        // Origin mode is one of xterm's flags, not a screen's: it goes
        // with a switch (#820), and `1049` restores the one it saved.
        feed_all(&mut emu, b"\x1b[?1049h");
        assert_eq!(emu.mode_state(6), ModeState::Set, "the alternate screen");
        feed_all(&mut emu, b"\x1b[?6l\x1b[?1049l\x1b[4l");
        assert_eq!(emu.mode_state(6), ModeState::Set, "the main screen again");
        assert_eq!(emu.ansi_mode_state(4), ModeState::Reset);
        feed_all(&mut emu, b"\x1b[?47h\x1b[?6l\x1b[?47l");
        assert_eq!(emu.mode_state(6), ModeState::Reset, "back from `47`");
    }

    /// Autowrap is always on here and `CSI ? 7 l` cannot turn it off, so
    /// DECRQM reports it permanently set, 3, before and after one. It was
    /// "not recognized", though termlens knows the mode (#959).
    #[test]
    fn decrqm_reports_autowrap_permanently_set() {
        let mut emu = emu_with(b"");
        assert_eq!(emu.mode_state(7), ModeState::PermanentlySet);
        for set in [&b"\x1b[?7l"[..], b"\x1b[?7h", b"\x1b[?7l\x1b[!p"] {
            feed_all(&mut emu, set);
            assert_eq!(emu.mode_state(7).report_value(), 3, "{set:?}");
        }
        // The reset did nothing, which is what the 3 says.
        feed_all(&mut emu, b"0123456789ab");
        assert_eq!(emu.snapshot().text(), "0123456789\nab\n\n");
    }

    /// Mode 12 is the blink half of the cursor `DECSCUSR` asks for: xterm
    /// keeps both in `cursor_blink_esc`, so the last of the two wins, and
    /// reports the mode from there. It was listed as unsupported, which
    /// put `CSI ? 12 l` on the list of every ncurses program that calls
    /// `curs_set(1)`, and `cursor_blink()` kept what `DECSCUSR` had said
    /// (#933). Whole and split at every byte.
    #[test]
    fn mode_12_is_the_blink_half_of_the_cursor_style() {
        use crate::CursorShape::{Bar, Block, Default, Underline};
        for (stream, shape, blink) in [
            ("x", Default, None),
            ("\x1b[1 q\x1b[?12l", Block, Some(false)),
            ("\x1b[2 q\x1b[?12h", Block, Some(true)),
            ("\x1b[ q\x1b[?12h", Block, Some(true)),
            ("\x1b[ q\x1b[?12l", Block, Some(false)),
            ("\x1b[3 q\x1b[?12l", Underline, Some(false)),
            ("\x1b[4 q\x1b[?12h", Underline, Some(true)),
            ("\x1b[5 q\x1b[?12l", Bar, Some(false)),
            ("\x1b[6 q\x1b[?12h", Bar, Some(true)),
            // The other way round, `DECSCUSR` has the last word.
            ("\x1b[?12h\x1b[6 q", Bar, Some(false)),
            ("\x1b[?12l\x1b[0 q", Block, Some(true)),
            // The mode alone names no shape.
            ("\x1b[?12h", Default, Some(true)),
            ("\x1b[?12h\x1b[?12l", Default, Some(false)),
            ("\x1b[?12h\x1b[7 q\x1b[8 q", Default, Some(true)),
            // terminfo's `cnorm` and `cvvis`, and other lists.
            ("\x1b[?12l\x1b[?25h", Default, Some(false)),
            ("\x1b[?12;25h", Default, Some(true)),
            ("\x1b[5 q\x1b[?25;12;1004l", Bar, Some(false)),
            // Both resets clear it, as xterm's `ReallyReset` does.
            ("\x1b[?12h\x1b[!p", Default, None),
            ("\x1b[5 q\x1b[?12l\x1bc", Default, None),
        ] {
            for cut in 0..stream.len() {
                let mut emu = emu_with(b"");
                feed_all(&mut emu, &stream.as_bytes()[..cut]);
                feed_all(&mut emu, &stream.as_bytes()[cut..]);
                let s = emu.snapshot();
                assert_eq!(
                    (s.cursor_shape(), s.cursor_blink()),
                    (shape, blink),
                    "{stream:?} cut at {cut}"
                );
                assert_eq!(s.unsupported(), [], "{stream:?} cut at {cut}");
                let set = match blink {
                    Some(true) => ModeState::Set,
                    _ => ModeState::Reset,
                };
                assert_eq!(emu.mode_state(12), set, "{stream:?} cut at {cut}");
            }
        }
        // Neither SRM, which is mode 12 without the `?`, nor a shape vt100
        // does not carry out touches it, and both are listed.
        for (sequence, shape) in [("\x1b[12l", "^[[12l"), ("\x1b[?12 l", "^[[?12 l")] {
            let s = emu_with(format!("\x1b[?12h{sequence}").as_bytes()).snapshot();
            assert_eq!(s.cursor_blink(), Some(true), "{sequence:?}");
            assert_eq!(s.unsupported(), [shape], "{sequence:?}");
        }
    }

    /// ANSI-mode DECRQM answers as xterm's `do_ansi_rqm` (misc.c
    /// 5408-5454): "permanently reset" for the modes xterm knows and never
    /// sets, reset for CRM, and for KAM, SRM and LNM the state termlens
    /// carries out, xterm's default, which no set or reset of theirs
    /// changes. Every mode but insert mode was "not recognized".
    #[test]
    fn ansi_decrqm_answers_the_modes_xterm_answers() {
        use ModeState::{NotRecognized, PermanentlyReset, Reset, Set};
        let expected = |mode| match mode {
            1 | 5 | 7 | 10 | 11 | 13..=19 => PermanentlyReset,
            2 | 3 | 4 | 20 => Reset,
            12 => Set,
            _ => NotRecognized,
        };
        for stream in [&b""[..], b"\x1b[2;20h\x1b[12l", b"\x1b[2;20h\x1b[12l\x1bc"] {
            let emu = emu_with(stream);
            for mode in 0..=25 {
                assert_eq!(
                    emu.ansi_mode_state(mode),
                    expected(mode),
                    "{stream:?}: {mode}"
                );
            }
        }
        assert_eq!(PermanentlyReset.report_value(), 4);
    }

    /// `DECSTR` clears the rendition, as xterm's soft reset does: a
    /// character written after it is plain (#687).
    #[test]
    fn a_soft_reset_clears_the_rendition() {
        let s = emu_with(b"\x1b[31;1;5;8;9m\x1b[!pX").snapshot();
        assert_eq!(s.find("X"), Some((0, 0)), "{s}");
        assert_eq!(*s.cell(0, 0).unwrap().style(), Style::default(), "{s}");
    }

    /// `DECSTR` clears the scroll margins and origin mode, and leaves the
    /// cursor where it was: vt100 homes it on both resets, so the replay
    /// moves it back (#687).
    #[test]
    fn a_soft_reset_clears_the_margins_and_origin_mode() {
        let s = emu_with(b"top\x1b[2;3r\x1b[?6h\x1b[!p\x1b[1;1HX").snapshot();
        assert_eq!(s.find("X"), Some((0, 0)), "{s}");
        // The margins are gone: a line feed on row 3 scrolls the whole
        // screen, not a region that ends there.
        let s = emu_with(b"top\x1b[2;3r\x1b[!p\x1b[3;1Hmid\x1b[4;1Hbot\r\nX").snapshot();
        assert_eq!(s.text(), "\nmid\nbot\nX", "{s}");
        // The cursor stays where the reset found it.
        let emu = emu_with(b"\x1b[2;4r\x1b[?6h\x1b[2;5H\x1b[!p");
        assert_eq!(emu.snapshot().cursor(), (2, 4, true));
    }

    /// `DECSTR` homes the saved cursor, and a restore after it finds the
    /// sets it reset (#687).
    #[test]
    fn a_soft_reset_homes_the_saved_cursor() {
        let s = emu_with(b"\x1b(0\x1b[3;5H\x1b7\x1b[!p\x1b[2;2H\x1b8q").snapshot();
        assert_eq!(s.find("q"), Some((0, 0)), "{s}");
    }

    /// `DECSTR` at a pending wrap leaves it pending: xterm's soft reset
    /// never clears its wrap flag, so the next character starts the next
    /// row, scrolling on the last one, and a wide character in the last
    /// two columns stays whole. The replay's `CUP` cannot address the
    /// column past the margin, and the next character overwrote the last
    /// one (#753). Whole and a character at a time; the last column keeps
    /// its attributes, the shadow's included, and the text after the reset
    /// is plain.
    #[test]
    fn a_soft_reset_keeps_a_pending_wrap() {
        for (stream, text, cursor) in [
            ("abcde\x1b[!pX", "abcde\nX\n\n", (1, 1)),
            ("abc\u{6f22}\x1b[!pX", "abc\u{6f22}\nX\n\n", (1, 1)),
            ("\x1b[4;1Habcde\x1b[!pX", "\n\nabcde\nX", (3, 1)),
            ("\x1b[4;1Habc\u{6f22}\x1b[!pX", "\n\nabc\u{6f22}\nX", (3, 1)),
            ("\x1b[1;5;9mabcde\x1b[!pX", "abcde\nX\n\n", (1, 1)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 5, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            let (row, col) = cursor;
            assert_eq!(s.cursor(), (row, col, true), "{stream:?}: {s}");
            assert!(s.row_wrapped(row - 1), "{stream:?}: {s}");
            assert_eq!(
                *s.cell(row, 0).unwrap().style(),
                Style::default(),
                "{stream:?}: {s}"
            );
        }
        let s = emu_with_size(4, 5, b"\x1b[1;5;9mabcde\x1b[!pX").snapshot();
        let last = *s.cell(0, 4).unwrap().style();
        assert!(last.bold && last.blink && last.strikethrough, "{last:?}");
    }

    /// The cursor `DECSTR` saves keeps a pending wrap. xterm's soft reset
    /// calls `CursorSave`, which records the wrap flag (cursor.c 408), and
    /// zeroes only the saved row and column (charproc.c 14559-14561);
    /// `CursorRestore` puts the flag back after the position (cursor.c
    /// 494). So a `DECRC` right after a reset taken at a pending wrap
    /// leaves the next character to start the second row, where termlens
    /// drew it over the top-left cell (#803). Whatever the top row holds,
    /// the reset's row included; whole and a character at a time; the top
    /// row's last cell keeps its attributes, the shadow's included.
    #[test]
    fn a_restore_after_a_soft_reset_at_a_pending_wrap_wraps() {
        for (stream, text) in [
            ("abcde\x1b[!p\x1b8X", "abcde\nX\n\n"),
            ("\x1b[3;1Habcde\x1b[!p\x1b8X", "\nX\nabcde\n"),
            ("fghij\x1b[3;1Habcde\x1b[!p\x1b8X", "fghij\nX\nabcde\n"),
            (
                "\x1b[5mfgh\x1b[0mij\x1b[3;1Habcde\x1b[!p\x1b8X",
                "fghij\nX\nabcde\n",
            ),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 5, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert_eq!(s.cursor(), (1, 1, true), "{stream:?}: {s}");
            assert_eq!(
                *s.cell(1, 0).unwrap().style(),
                Style::default(),
                "{stream:?}"
            );
        }
        let s = emu_with_size(4, 5, b"\x1b[5mfghij\x1b[0m\x1b[3;1Habcde\x1b[!p\x1b8X").snapshot();
        assert!(s.cell(0, 4).unwrap().style().blink, "{s}");
        // Not at a pending wrap, the restore is to the top-left, as before.
        let s = emu_with_size(4, 5, b"abcd\x1b[!p\x1b8X").snapshot();
        assert_eq!(s.text(), "Xbcd\n\n\n", "{s}");
    }

    /// An erase at a pending wrap starts from the last column and cancels
    /// the wrap, as xterm's does: `ClearRight`, `ClearInLine2` and
    /// `ClearScreen` (util.c) erase from the cursor's column, which xterm
    /// keeps on the last one, and reset its wrap flag. vt100 keeps the
    /// cursor past the last column, where `CSI K` cleared nothing and the
    /// next character started the next row (#809). Every erase of the grid,
    /// whole and a character at a time. ED 3 erases no cell and cancels
    /// nothing in xterm, and EL 3 is no erase at all, so the wrap stays.
    #[test]
    fn an_erase_at_a_pending_wrap_cancels_it() {
        let rows = "\x1b[3;1Hklmno\x1b[4;1Hpqrs\x1b[1;1Hfghij\x1b[2;1Habcde";
        for (erase, text) in [
            ("\x1b[K", "fghij\nabcdX\nklmno\npqrs"),
            ("\x1b[0K", "fghij\nabcdX\nklmno\npqrs"),
            ("\x1b[1K", "fghij\n    X\nklmno\npqrs"),
            ("\x1b[2K", "fghij\n    X\nklmno\npqrs"),
            ("\x1b[2;5K", "fghij\n    X\nklmno\npqrs"),
            ("\x1b[J", "fghij\nabcdX\n\n"),
            ("\x1b[1J", "\n    X\nklmno\npqrs"),
            ("\x1b[2J", "\n    X\n\n"),
            ("\x1b[X", "fghij\nabcdX\nklmno\npqrs"),
            ("\x1b[3X", "fghij\nabcdX\nklmno\npqrs"),
            ("\x1b[?K", "fghij\nabcdX\nklmno\npqrs"),
            ("\x1b[?2K", "fghij\n    X\nklmno\npqrs"),
            ("\x1b[?J", "fghij\nabcdX\n\n"),
            ("\x1b[?1J", "\n    X\nklmno\npqrs"),
        ] {
            let stream = format!("{rows}{erase}X");
            let (whole, bytewise) = whole_and_bytewise(4, 5, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{erase:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{erase:?}: {s}");
            assert_eq!(s.cursor(), (1, 4, true), "{erase:?}: {s}");
            assert!(!s.row_wrapped(1), "{erase:?}: {s}");
        }
        for erase in ["\x1b[3J", "\x1b[3K"] {
            let s = emu_with_size(4, 5, format!("{rows}{erase}X").as_bytes()).snapshot();
            assert_eq!(s.text(), "fghij\nabcde\nXlmno\npqrs", "{erase:?}: {s}");
        }
        // A wide character in the last two columns is erased whole, as
        // xterm erases the cell the cursor splits.
        let s = emu_with_size(4, 5, "abc\u{6f22}\x1b[KX".as_bytes()).snapshot();
        assert_eq!(s.text(), "abc X\n\n\n", "{s}");
        // The cell is erased in the attributes in force, as the erase
        // would have erased it, and the cursor stays on it.
        let s = emu_with_size(4, 5, b"abcde\x1b[41m\x1b[K").snapshot();
        assert_eq!(s.text(), "abcd\n\n\n", "{s}");
        assert_eq!(s.cell(0, 4).unwrap().style().bg, Color::Indexed(1), "{s}");
        assert_eq!(s.cell(0, 3).unwrap().style().bg, Color::Default, "{s}");
        assert_eq!(s.cursor(), (0, 4, true), "{s}");
        // A soft reset right after keeps no wrap, as there is none (#753).
        let s = emu_with_size(4, 5, b"abcde\x1b[K\x1b[!pX").snapshot();
        assert_eq!(s.text(), "abcdX\n\n\n", "{s}");
    }

    /// `DECSTR` written with a parameter is `DECSTR`: xterm's parse table
    /// reaches `CASE_DECSTR` (charproc.c 6154) from `CSI !` with or without
    /// parameters, and resets whatever they are. termlens took the reset
    /// only with none, so `CSI 1 ! p` reset nothing, the rendition and
    /// origin mode included, and nothing was on record (#801). A
    /// sub-parameter is rejected there, and a `SP` before the `!` makes it
    /// another sequence.
    ///
    /// A parameter written *after* the `!` is not one: xterm's table for
    /// `CSI !` sends a digit, `:` or `;` to `CASE_CSI_IGNORE` (VTPrsTbl.c
    /// 1188-1201), and vte goes from its intermediate state to `CsiIgnore`,
    /// so the sequence does nothing and, dispatched to nobody, is listed
    /// nowhere. Taking every parameter for #801 made `CSI ! 1 p` a full
    /// soft reset. The same holds after the `SP` of DECSCUSR (1837-1850):
    /// `CSI SP 2 q` sets no cursor shape.
    #[test]
    fn a_soft_reset_written_with_a_parameter_is_one() {
        for reset in ["\x1b[1!p", "\x1b[0!p", "\x1b[1;2!p"] {
            let s = emu_with(format!("\x1b[1;5;9m{reset}X").as_bytes()).snapshot();
            assert_eq!(
                *s.cell(0, 0).unwrap().style(),
                Style::default(),
                "{reset:?}"
            );
            assert!(
                s.unsupported().is_empty(),
                "{reset:?}: {:?}",
                s.unsupported()
            );
            // Origin mode off and the cursor where it was: the report
            // counts from the top of the screen.
            let emu = emu_with(format!("\x1b[2;4r\x1b[?6h\x1b[2;5H{reset}").as_bytes());
            assert_eq!(emu.snapshot().cursor(), (2, 4, true), "{reset:?}");
            assert_eq!(emu.reported_position(), (2, 4), "{reset:?}");
        }
        for (other, shape) in [("\x1b[1:2!p", "^[[1:2!p"), ("\x1b[ !p", "^[[ !p")] {
            let s = emu_with(format!("\x1b[1m{other}X").as_bytes()).snapshot();
            assert!(s.cell(0, 0).unwrap().style().bold, "{other:?}");
            assert_eq!(s.unsupported(), [shape], "{other:?}");
        }
        for ignored in ["\x1b[!1p", "\x1b[!;p", "\x1b[1!2p"] {
            let stream = format!("\x1b(0\x1b[4h\x1b[1;5;9m{ignored}qX");
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{ignored:?}");
            let s = whole.snapshot();
            // The rendition, the character set and insert mode as they were.
            assert_eq!(s.row_text(0).trim_end(), "\u{2500}X", "{ignored:?}");
            let style = *s.cell(0, 0).unwrap().style();
            assert!(
                style.bold && style.blink && style.strikethrough,
                "{ignored:?}: {style:?}"
            );
            assert!(s.insert_mode(), "{ignored:?}");
            assert!(
                s.unsupported().is_empty(),
                "{ignored:?}: {:?}",
                s.unsupported()
            );
            // Origin mode still on: the report counts from the top margin.
            let emu = emu_with(format!("\x1b[2;4r\x1b[?6h\x1b[2;5H{ignored}").as_bytes());
            assert_eq!(emu.reported_position(), (1, 4), "{ignored:?}");
            // And the cursor still hidden.
            let s = emu_with(format!("\x1b[?25l{ignored}").as_bytes()).snapshot();
            assert!(!s.cursor().2, "{ignored:?}");
        }
        let s = emu_with(b"\x1b[4 q\x1b[ 2q").snapshot();
        assert_eq!(s.cursor_shape(), crate::CursorShape::Underline);
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    }

    /// The tracker follows vt100's margins and origin mode, which vt100
    /// keeps per grid and does not expose, so a report is checked here
    /// against what vt100 does with the `CUP` an application sends back:
    /// under origin mode `CSI H` lands on the top margin, and outside it on
    /// row 0, and the report must count from exactly that row (#689). The
    /// streams mix every sequence that moves either — regions valid and
    /// not, both screen switches, the saves, both resets — with resizes.
    #[test]
    fn insert_and_delete_line_move_the_cursor_to_the_left_margin() {
        // xterm's `InsertLine` and `DeleteLine` (util.c): the cursor goes
        // to the left margin and a pending wrap is reset (#686). Text,
        // cursor and wrap flags, fed whole and byte by byte.
        let two_rows = "abcdefghij\r\nklmnopqrst";
        for (stream, text, cursor) in [
            (
                format!("{two_rows}\x1b[2;5H\x1b[LX"),
                "abcdefghij\nX\nklmnopqrst\n",
                (1, 1),
            ),
            (
                format!("{two_rows}\x1b[1;5H\x1b[MX"),
                "Xlmnopqrst\n\n\n",
                (0, 1),
            ),
            (
                format!("{two_rows}\x1b[2;5H\x1b[0;7LX"),
                "abcdefghij\nX\nklmnopqrst\n",
                (1, 1),
            ),
            (format!("{two_rows}\x1b[1;5H\x1b[2:1MX"), "X\n\n\n", (0, 1)),
            // Pending wrap: X lands at the start of the inserted row and
            // the row it would have wrapped onto keeps its `a`.
            ("abcdefghij\x1b[LX".to_owned(), "X\nabcdefghij\n\n", (0, 1)),
            ("abcdefghij\x1b[MX".to_owned(), "X\n\n\n", (0, 1)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}");
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
        }
    }

    #[test]
    fn insert_and_delete_line_outside_the_region_leave_the_cursor() {
        // Outside the scroll region xterm ignores both, and so does vt100:
        // the cursor keeps its column. On the margins it is inside (#686).
        // The region goes with a switch of screens, as xterm keeps one for
        // both (#820).
        for (stream, at) in [
            ("\x1b[2;3r\x1b[4;5H\x1b[LX", (3, 4)),
            ("\x1b[2;3r\x1b[1;5H\x1b[MX", (0, 4)),
            ("\x1b[2;3r\x1b[3;5H\x1b[LX", (2, 0)),
            ("\x1b[2;3r\x1b[2;5H\x1b[MX", (1, 0)),
            ("\x1b[2;3r\x1b[?47h\x1b[4;5H\x1b[LX", (3, 4)),
            ("\x1b[2;3r\x1b[?1049h\x1b[4;5H\x1b[LX", (3, 4)),
            ("\x1b[2;3r\x1b[?47h\x1b[r\x1b[?47l\x1b[4;5H\x1b[LX", (3, 0)),
            ("\x1b[2;3r\x1b[?47h\x1b[?47l\x1b[4;5H\x1b[LX", (3, 4)),
            (
                "\x1b[?47h\x1b[1;2r\x1b[?47l\x1b[?47h\x1b[4;5H\x1b[LX",
                (3, 4),
            ),
            (
                "\x1b[?47h\x1b[1;2r\x1b[?47l\x1b[?1049h\x1b[4;5H\x1b[LX",
                (3, 4),
            ),
            // A resize clears the region, and a region that is no region
            // is ignored, as xterm ignores it (#821): the one before stays.
            ("\x1b[1;2r\x1b[3;3rRESIZE\x1b[4;5H\x1b[LX", (3, 0)),
            ("\x1b[1;2r\x1b[3;3r\x1b[4;5H\x1b[LX", (3, 4)),
            ("\x1b[3;3r\x1b[4;5H\x1b[LX", (3, 0)),
            ("\x1b[1;2r\x1b[4;5H\x1b[LX", (3, 4)),
        ] {
            let (before, after) = stream.split_once("RESIZE").unwrap_or((stream, ""));
            let mut emu = Vt100Emulator::new(4, 10, 0, crate::graphics::DEFAULT_CAPTURE, false);
            feed_all(&mut emu, before.as_bytes());
            if !after.is_empty() {
                emu.set_size(5, 10);
            }
            feed_all(&mut emu, after.as_bytes());
            let s = emu.snapshot();
            let x = s.text().lines().enumerate().find_map(|(row, line)| {
                line.find('X')
                    .map(|col| (u16::try_from(row).unwrap(), u16::try_from(col).unwrap()))
            });
            assert_eq!(x, Some(at), "{stream:?}\n{s}");
        }
    }

    #[test]
    fn the_report_origin_follows_vt100s_margins_and_origin_mode() {
        const PIECES: &[&str] = &[
            "\x1b[2;4r",
            "\x1b[3r",
            "\x1b[r",
            "\x1b[;3r",
            "\x1b[4;2r",
            "\x1b[2:1;5r",
            "\x1b[9;99r",
            "\x1b[?6h",
            "\x1b[?6l",
            "\x1b[?6;1049h",
            "\x1b[?1049;6h",
            "\x1b7",
            "\x1b8",
            "\x1b[s",
            "\x1b[u",
            "\x1b[?1048h",
            "\x1b[?1048l",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?47h",
            "\x1b[?47l",
            "\x1b[?1047h",
            "\x1b[!p",
            "\x1bc",
            "ab\r\n",
            "\x1b[3;2H",
            "RESIZE",
        ];
        let mut seed: u64 = 0x0689_0687_0685;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };
        for case in 0..3000 {
            let ops: Vec<&str> = (0..16).map(|_| PIECES[next(PIECES.len())]).collect();
            let sizes = [(5, 8), (6, 8), (6, 9)];
            let run = |extra: &[u8]| {
                let mut emu = Vt100Emulator::new(5, 8, 0, crate::graphics::DEFAULT_CAPTURE, false);
                for (i, op) in ops.iter().enumerate() {
                    if *op == "RESIZE" {
                        let (rows, cols) = sizes[i % sizes.len()];
                        emu.set_size(rows, cols);
                    } else {
                        feed_all(&mut emu, op.as_bytes());
                    }
                }
                feed_all(&mut emu, extra);
                emu
            };
            let emu = run(b"");
            let homed = run(b"\x1b[H");
            assert_eq!(
                emu.tracker.report_origin_row(),
                homed.cursor_position().0,
                "case {case}: {ops:?}"
            );
            // The region `IL` and `DL` act in (#686): under origin mode
            // vt100 homes the cursor to the top margin and clamps it to
            // the bottom one, and no row past them is inside.
            let top = run(b"\x1b[?6h").cursor_position().0;
            let bottom = run(b"\x1b[?6h\x1b[999H").cursor_position().0;
            let (rows, _) = emu.size();
            for row in 0..rows {
                assert_eq!(
                    emu.tracker.in_scroll_region(row),
                    (top..=bottom).contains(&row),
                    "case {case}, row {row}: {ops:?}"
                );
            }
        }
    }

    /// `ICH` with the cursor on the second half of a wide character erases
    /// the character before it shifts the row, as xterm's `InsertChar`
    /// does (`RepairInsertChar`, util.c 1887). vt100 kept the character
    /// whole and inserted after it (#822). On the first half nothing is
    /// split, and the character moves right whole in both.
    #[test]
    fn ich_on_the_second_half_of_a_wide_character_erases_it() {
        for (stream, text, cursor) in [
            ("\u{6f22}x\x1b[2G\x1b[@", "   x", (0, 1)),
            ("\u{6f22}x\x1b[2G\x1b[2@", "    x", (0, 1)),
            ("\u{6f22}x\x1b[2G\x1b[0@", "   x", (0, 1)),
            ("\u{6f22}x\x1b[1G\x1b[@", " \u{6f22}x", (0, 0)),
            ("ab\u{6f22}x\x1b[4G\x1b[@y", "ab y x", (0, 4)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 10, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        // The erase is in the attributes in force, as xterm's
        // `ClearInLine2` clears with the current background.
        let s = emu_with_size(2, 10, "\u{6f22}x\x1b[2G\x1b[41m\x1b[@".as_bytes()).snapshot();
        assert_eq!(s.cell(0, 0).unwrap().style().bg, Color::Indexed(1), "{s}");
    }

    /// `DCH` with the cursor on the second half of a wide character blanks
    /// the first half in the colours in force before it shifts the row, as
    /// xterm's `DeleteChar` does (`DamagedCurCells` and `ClearInLine`,
    /// util.c 2036-2042). vt100's `Row::remove` blanked it in the
    /// character's own attributes, in the grid and in the shadow (#891).
    /// From a pending wrap the delete starts on the last column (#814),
    /// here the second half. A delete from the first half splits nothing
    /// under the cursor; with no colour in force the blank its second half
    /// leaves is the default, in xterm as here.
    #[test]
    fn dch_on_the_second_half_of_a_wide_character_blanks_it_in_colours() {
        for (stream, styles) in [
            ("\x1b[7mab\u{6771}\x1b[0m\x1b[4G\x1b[P", "0: 0-1 reverse"),
            (
                "\x1b[7;5;9mab\u{6771}\x1b[0m\x1b[4G\x1b[P",
                "0: 0-1 blink reverse strikethrough",
            ),
            (
                "\x1b[7mab\u{6771}\x1b[0m\x1b[44m\x1b[4G\x1b[P",
                "0: 0-1 reverse; 2 bg=4; 7 bg=4",
            ),
            ("\x1b[7mabcdef\u{6771}\x1b[0m\x1b[P", "0: 0-5 reverse"),
            ("\x1b[7m\u{6771}x\x1b[0m\x1b[1G\x1b[P", "0: 1 reverse"),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(2, 8, &stream), styles, "{stream:?}");
        }
        for (stream, text, cursor) in [
            ("ab\u{6771}x\x1b[4G\x1b[P", "ab x", (0, 3)),
            ("ab\u{6771}xy\x1b[4G\x1b[2P", "ab y", (0, 3)),
            ("abcdef\u{6771}\x1b[PX", "abcdef X", (0, 7)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
    }

    /// `DCH` whose range ends on the first half of a wide character blanks
    /// the second half it leaves in the colours in force before it shifts
    /// the row, as xterm's `DeleteChar` does: `DamagedCurCells` runs the
    /// range on to the character's last column (util.c 200-211), and
    /// `ClearInLine` clears it (util.c 2036-2042). vt100 left the blank in
    /// the default, whatever colour was in force (#891). A range that
    /// splits two characters blanks what it leaves of both, one that runs
    /// to the last column leaves nothing, and the blank takes the colours
    /// alone, as every erase does (#817). On 8x2.
    #[test]
    fn dch_ending_on_the_first_half_of_a_wide_character_blanks_the_second_in_colours() {
        for (stream, styles) in [
            (
                "\x1b[7ma\u{6771}b\x1b[0m\x1b[44m\x1b[1G\x1b[2P",
                "0: 0 bg=4; 1 reverse; 6-7 bg=4",
            ),
            (
                "\x1b[7m\u{6771}x\x1b[0m\x1b[44m\x1b[1G\x1b[P",
                "0: 0 bg=4; 1 reverse; 7 bg=4",
            ),
            (
                "\x1b[7mabcdef\u{6771}\x1b[0m\x1b[44m\x1b[7G\x1b[P",
                "0: 0-5 reverse; 6-7 bg=4",
            ),
            (
                "\x1b[7m\u{6771}a\u{6771}\x1b[0m\x1b[44m\x1b[2G\x1b[3P",
                "0: 0-1 bg=4; 5-7 bg=4",
            ),
            (
                "\x1b[7mabcde\u{6771}\x1b[0m\x1b[44m\x1b[6G\x1b[5P",
                "0: 0-4 reverse; 5-7 bg=4",
            ),
            (
                "\x1b[7ma\u{6771}b\x1b[44m\x1b[1G\x1b[2P",
                "0: 0 bg=4; 1 reverse; 6-7 bg=4",
            ),
            (
                "\x1b[7;5;9ma\u{6771}b\x1b[1G\x1b[2P",
                "0: 1 blink reverse strikethrough",
            ),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(2, 8, &stream), styles, "{stream:?}");
        }
        for (stream, text, cursor) in [
            ("a\u{6771}b\x1b[1G\x1b[2P", " b", (0, 0)),
            ("\u{6771}a\u{6771}x\x1b[2G\x1b[3P", "  x", (0, 1)),
            ("abcdef\u{6771}\x1b[7G\x1b[PX", "abcdefX", (0, 7)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
    }

    /// An insert that pushes a wide character across the right margin
    /// erases both its halves in the colours in force first, as xterm's
    /// `InsertChar` repairs "the text which will be shifted into the
    /// right-margin" (`DamagedCells` at `max_col - amount + 1`, util.c
    /// 1935-1952): `ICH`, and every character insert mode draws, which
    /// xterm's `WriteText` inserts with `InsertChar`. vt100's `Row::insert`
    /// left the half that stays a blank in the character's own attributes,
    /// in the grid and in the shadow. The first half on the cursor's own
    /// column, a character that wraps in insert mode, and the selector that
    /// widens a character in insert mode push it the same way. On 8x2.
    #[test]
    fn an_insert_that_pushes_a_wide_character_past_the_margin_erases_it_in_colours() {
        for (stream, styles) in [
            ("\x1b[7mabcdef\u{6771}\x1b[0m\x1b[H\x1b[@", "0: 1-6 reverse"),
            ("\x1b[7mabcde\u{6771}\x1b[0m\x1b[H\x1b[2@", "0: 2-6 reverse"),
            (
                "\x1b[7mabcdef\u{6771}\x1b[0m\x1b[1;7H\x1b[@",
                "0: 0-5 reverse",
            ),
            (
                "\x1b[7;5;9mabcdef\u{6771}\x1b[0m\x1b[H\x1b[@",
                "0: 1-6 blink reverse strikethrough",
            ),
            ("abcdef\u{6771}\x1b[H\x1b[44m\x1b[@", "0: 0 bg=4; 7 bg=4"),
            (
                "\x1b[7mabcde\u{6771}\x1b[0m\x1b[H\x1b[4hXY",
                "0: 2-6 reverse",
            ),
            (
                "\x1b[2;1H\x1b[7mabcdef\u{6771}\x1b[0m\x1b[1;8H\x1b[4hXY",
                "1: 1-6 reverse",
            ),
            (
                "ab\x1b[7mcde\u{6771}\x1b[0m\x1b[H\x1b[4h\x1b[C\u{2764}\u{fe0f}",
                "0: 4-6 reverse",
            ),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(2, 8, &stream), styles, "{stream:?}");
        }
        for (stream, text) in [
            ("abcdef\u{6771}\x1b[H\x1b[@", " abcdef"),
            ("abcdef\u{6771}\x1b[H\x1b[4hX", "Xabcdef"),
            ("abcdef\u{6771}\x1b[1;7H\x1b[@", "abcdef"),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert!(
                !s.cell(0, 7).unwrap().is_wide_continuation(),
                "{stream:?}: {s}"
            );
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
    }

    /// A character drawn on the second half of a wide character erases the
    /// character first, both halves, in the colours in force, as xterm's
    /// `WriteText` "fill[s] the rest of it with blanks" (`DamagedCurCells`
    /// and `ClearInLine`, util.c 1563-1572). vt100's `text_cleanup` blanked
    /// the first half in the character's own attributes, in the grid and in
    /// the shadow. Any motion gets the cursor there, a `BS` too, and a wide
    /// character or insert mode draws the same; on the first half nothing
    /// changes. On 8x1, whole and a byte at a time.
    #[test]
    fn a_character_drawn_on_a_wide_characters_second_half_erases_it_in_colours() {
        for (stream, text, styles) in [
            ("\x1b[7m\u{6771}\x1b[0m\x1b[2GX", " X", "(none)"),
            (
                "\x1b[7m\u{6771}\x1b[0m\x1b[44m\x1b[2GX",
                " X",
                "0: 0-1 bg=4",
            ),
            ("\x1b[5;9m\u{6771}\x1b[0m\x08X", " X", "(none)"),
            ("ab\x1b[7m\u{6771}\x1b[0m\x1b[4D\x1b[3CX", "ab X", "(none)"),
            (
                "\x1b[7m\u{6771}\u{4eac}\x1b[0m\x1b[2G\u{4eac}",
                " \u{4eac}",
                "(none)",
            ),
            ("\x1b[7m\u{6771}\x1b[0m\x1b[2G\x1b[4hX", " X", "(none)"),
            ("\x1b[7m\u{6771}\x1b[0m\x1b[44m\x1b[HX", "X", "0: 0-1 bg=4"),
        ] {
            let stream = format!("{stream}\x1b[0m");
            assert_eq!(styles_of(1, 8, &stream), styles, "{stream:?}");
            let s = emu_with_size(1, 8, stream.as_bytes()).snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
    }

    /// A character that draws nothing where the cursor is, on the second
    /// half of a wide character, erases nothing. A wide character with one
    /// column left goes to the next row: xterm's `dotext` finds it wider
    /// than what is left and wraps before it calls `WriteText`. A
    /// combining mark, a zero-width character and a soft hyphen join the
    /// character (`addXtermCombining`), and a C1 control draws nothing.
    /// Every one of them erased the character (#911). One case per row of
    /// the issue's table, on 8x2, whole and a character at a time.
    #[test]
    fn a_character_that_draws_nothing_on_a_second_half_erases_nothing() {
        for (stream, text, cursor) in [
            (
                "abcdef\u{6771}\x1b[8G\u{4eac}",
                "abcdef\u{6771}\n\u{4eac}",
                (1, 2),
            ),
            ("\u{6771}\x1b[2G\u{301}", "\u{6771}\u{301}\n", (0, 1)),
            ("\u{6771}\x1b[2G\u{200b}", "\u{6771}\u{200b}\n", (0, 1)),
            ("\u{6771}\x1b[2G\u{200d}", "\u{6771}\u{200d}\n", (0, 1)),
            ("\u{6771}\x1b[2G\u{ad}", "\u{6771}\u{ad}\n", (0, 1)),
            ("\u{6771}\x1b[2G\u{85}", "\u{6771}\n", (0, 1)),
            // Insert mode reserves nothing for any of them on this row.
            (
                "\u{6771}ab\x1b[4h\x1b[2G\u{301}",
                "\u{6771}\u{301}ab\n",
                (0, 1),
            ),
        ] {
            let (whole, bytewise) = whole_and_bytewise(2, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
        }
        // The wide character still ends its row, so the row is still
        // wrapped into the next one.
        let s = emu_with_size(2, 8, "abcdef\u{6771}\x1b[8G\u{4eac}".as_bytes()).snapshot();
        assert!(s.row_wrapped(0), "{s}");
        assert_eq!(s.logical_text(), "abcdef\u{6771}\u{4eac}");
    }

    /// The next character that is drawn there still erases the wide
    /// character, with the mark that joined it meanwhile, in insert mode
    /// too: what draws nothing leaves the question open (#911).
    #[test]
    fn a_drawn_character_after_one_that_draws_nothing_still_erases_the_wide_one() {
        for (stream, text) in [
            ("\u{6771}ab\x1b[2G\u{301}X", " Xab"),
            ("\u{6771}ab\x1b[2G\u{200b}\u{301}X", " Xab"),
            ("\u{6771}ab\x1b[2G\u{85}X", " Xab"),
            ("\u{6771}ab\x1b[2G\u{fe0f}X", " Xab"),
            ("\u{6771}ab\x1b[4h\x1b[2G\u{301}X", " X ab"),
            ("\u{6771}ab\x1b[4h\x1b[2GX", " X ab"),
            ("\u{6771}\u{6771}\x1b[2G\u{301}\u{4eac}", " \u{4eac}"),
        ] {
            let stream = format!("\x1b[7m{stream}");
            // The blanks take the colours in force, none, and not the
            // character's own attributes.
            let (whole, bytewise) = whole_and_bytewise(2, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.row_text(0).trim_end(), text, "{stream:?}: {s}");
            assert!(!s.cell(0, 0).unwrap().style().reverse, "{stream:?}: {s}");
        }
    }

    /// Drawing over the second half of a wide character that ends its row
    /// leaves the row wrapped into the next: xterm's `WriteText` blanks the
    /// character with `ClearInLine`, which never touches the wrap flag.
    /// vt100 took the erase of the last column for the end of the line, and
    /// `logical_text` cut the line there (#915). The blank still takes the
    /// colours in force alone. On 8x3, whole and a character at a time.
    #[test]
    fn a_character_over_a_wide_character_that_ends_its_row_keeps_the_soft_wrap() {
        for (then, logical) in [
            ("\x1b[1;8HX", "abcdef XNEXT\n"),
            ("\x1b[1;7HX", "abcdefX NEXT\n"),
            // What joined the character first goes with it.
            ("\x1b[1;8H\u{301}X", "abcdef XNEXT\n"),
            // The `X` that takes the last column leaves a wrap pending, as
            // any other character there.
            ("\x1b[1;8HXY", "abcdef XYEXT\n"),
        ] {
            let stream = format!("abcdef\u{6771}NEXT{then}");
            let (whole, bytewise) = whole_and_bytewise(3, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert!(s.row_wrapped(0), "{stream:?}: {s}");
            assert_eq!(s.logical_text(), logical, "{stream:?}: {s}");
        }
        for (sgr, styles) in [
            ("\x1b[44;7m", "0: 6 bg=4; 7 bg=4 reverse"),
            ("\x1b[44;5;9m", "0: 6 bg=4; 7 bg=4 blink strikethrough"),
            ("\x1b[7m", "0: 7 reverse"),
        ] {
            let stream = format!("abcdef\u{6771}NEXT{sgr}\x1b[1;8HX\x1b[0m");
            assert_eq!(styles_of(3, 8, &stream), styles, "{stream:?}");
        }
        // Drawn over the first half by the right half of a wide character,
        // the row's wrap is ended by vt100 itself (LIMITATIONS).
        let s = emu_with_size(3, 8, "abcdef\u{6771}NEXT\x1b[1;6H\u{4eac}".as_bytes()).snapshot();
        assert!(!s.row_wrapped(0), "{s}");
        assert_eq!(s.logical_text(), "abcde\u{4eac}\nNEXT\n", "{s}");
    }

    /// The scroll region and origin mode move the cursor as xterm's do
    /// (#821): `DECSTBM` sets a region only when its bottom is below its
    /// top and homes to row 0 outside origin mode (`CASE_DECSTBM`,
    /// charproc.c 4773); `CUU` and `CPL` from below the region stop at its
    /// top margin, and `CUD` and `CNL` from above it at its bottom margin
    /// (`CursorDown` and `CursorUp`, cursor.c 251 and 271); `RI` above the
    /// region is `CursorUp` (`RevIndex`, cursor.c 319); and `VPA` under
    /// origin mode counts from the top margin and stops at the bottom one
    /// (`CASE_VPA`, charproc.c 3952). One case per row of the issue's
    /// table, on 10x6.
    #[test]
    fn the_scroll_region_and_origin_mode_move_the_cursor_as_xterm_does() {
        let rows = "0\r\n1\r\n2\r\n3\r\n4\r\n5";
        for (stream, text, cursor) in [
            // a
            ("top\x1b[3;5rX".to_owned(), "Xop\n\n\n\n\n", (0, 1)),
            // b
            (
                format!("{rows}\x1b[2;4r\x1b[4;4r\x1b[4;1H\nX"),
                "0\n2\n3\nX\n4\n5",
                (3, 1),
            ),
            (
                format!("{rows}\x1b[2;4r\x1b[9;99r\x1b[4;1H\nX"),
                "0\n2\n3\nX\n4\n5",
                (3, 1),
            ),
            // c
            (
                "\x1b[3;4r\x1b[1;1H\x1b[10BX".to_owned(),
                "\n\n\nX\n\n",
                (3, 1),
            ),
            (
                "\x1b[2;3r\x1b[6;1H\x1b[10AX".to_owned(),
                "\nX\n\n\n\n",
                (1, 1),
            ),
            (
                "\x1b[3;4r\x1b[1;5H\x1b[10EX".to_owned(),
                "\n\n\nX\n\n",
                (3, 1),
            ),
            (
                "\x1b[2;3r\x1b[6;5H\x1b[10FX".to_owned(),
                "\nX\n\n\n\n",
                (1, 1),
            ),
            // From inside the region the margins stop them, as before.
            (
                "\x1b[2;3r\x1b[2;1H\x1b[10BX".to_owned(),
                "\n\nX\n\n\n",
                (2, 1),
            ),
            (
                "\x1b[2;3r\x1b[3;1H\x1b[10AX".to_owned(),
                "\nX\n\n\n\n",
                (1, 1),
            ),
            // d
            (
                format!("{rows}\x1b[3;5r\x1b[1;1H\x1bM"),
                "0\n1\n2\n3\n4\n5",
                (0, 0),
            ),
            (
                format!("{rows}\x1b[3;5r\x1b[2;3H\x1bMX"),
                "0 X\n1\n2\n3\n4\n5",
                (0, 3),
            ),
            // At the top margin it still scrolls the region.
            (
                format!("{rows}\x1b[3;5r\x1b[3;1H\x1bM"),
                "0\n1\n\n2\n3\n5",
                (2, 0),
            ),
            // e
            (
                "\x1b[3;5r\x1b[?6h\x1b[1dX".to_owned(),
                "\n\nX\n\n\n",
                (2, 1),
            ),
            (
                "\x1b[3;5r\x1b[?6h\x1b[9dX".to_owned(),
                "\n\n\n\nX\n",
                (4, 1),
            ),
            ("\x1b[3;5r\x1b[1dX".to_owned(), "X\n\n\n\n\n", (0, 1)),
        ] {
            let (whole, bytewise) = whole_and_bytewise(6, 10, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        // The report counts from the margin xterm's `DECSTBM` left set,
        // under origin mode: an ignored region leaves the one before.
        let emu = emu_with_size(6, 10, b"\x1b[2;4r\x1b[4;4r\x1b[?6h\x1b[2;3H");
        assert_eq!(emu.reported_position(), (1, 2));
        assert_eq!(emu.snapshot().cursor(), (2, 2, true));
    }

    /// A restore under origin mode keeps the cursor inside the region:
    /// xterm's `CursorRestoreFlags` puts it back through `CursorSet` with
    /// the restored flags, which under `ORIGIN` clamp the row to the bottom
    /// margin, and only from below, then puts back the wrap flag (cursor.c
    /// 484-494 and 86-91). vt100 restored the saved row, below a region set
    /// since (#892). The issue's two cases on 8x5, then a row saved above
    /// the region, a save made without origin mode, and a pending wrap,
    /// which stays pending on the margin: the next character scrolls the
    /// region.
    #[test]
    fn a_restore_under_origin_mode_keeps_the_cursor_in_the_region() {
        for (stream, text, cursor) in [
            ("\x1b[?6h\x1b[9d\x1b7\x1b[2;4r\x1b8Z", "\n\n\nZ\n", (3, 1)),
            (
                "\x1b[?6h\x1b[9d\x1b[?1049h\x1b[2;4r\x1b[?1049lZ",
                "\n\n\nZ\n",
                (3, 1),
            ),
            ("\x1b[?6h\x1b7\x1b[3;4r\x1b8Z", "Z\n\n\n\n", (0, 1)),
            ("\x1b[9d\x1b7\x1b[2;4r\x1b[?6h\x1b8Z", "\n\n\n\nZ", (4, 1)),
            (
                "\x1b[?6h\x1b[5;1Habcdefgh\x1b7\x1b[2;4r\x1b[2;1Hxy\x1b8Z",
                "\nxy\n\nZ\nabcdefgh",
                (3, 1),
            ),
        ] {
            let (whole, bytewise) = whole_and_bytewise(5, 8, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        // The report counts from the top margin, as the restore left
        // origin mode on.
        let emu = emu_with_size(5, 8, b"\x1b[?6h\x1b[9d\x1b7\x1b[2;4r\x1b8");
        assert_eq!(emu.reported_position(), (2, 0));
        assert_eq!(emu.snapshot().cursor(), (3, 0, true));
    }

    /// A switch of screens keeps the cursor, the scroll region and origin
    /// mode, as xterm's does: `SwitchBufs` (charproc.c 9564) swaps the
    /// line buffers and moves neither the cursor nor the margins, and
    /// origin mode is one of the terminal's flags. vt100 keeps all three
    /// per grid, and `?1049h` cleared the alternate grid's (#820). One case
    /// per row of the issue's table, on 10x4.
    #[test]
    fn a_switch_of_screens_keeps_the_cursor_and_the_region() {
        for (stream, text, cursor) in [
            ("ab\r\nabc\x1b[?1049hX", "\n   X\n\n", (1, 4)),
            ("ab\r\nabc\x1b[?47hX", "\n   X\n\n", (1, 4)),
            ("abc\x1b[?47h\x1b[4;6H\x1b[?47lX", "abc\n\n\n     X", (3, 6)),
            (
                "\x1b[2;3r\x1b[?1049h\x1b[2;1Ha\r\nb\r\nc",
                "\nb\nc\n",
                (2, 1),
            ),
            // Origin mode goes across too, and `CUP` counts from the
            // region's top on the alternate screen.
            ("\x1b[2;3r\x1b[?6h\x1b[?1049h\x1b[1;1HX", "\nX\n\n", (1, 1)),
            // The region set on the alternate screen comes back with
            // `47`, and `1049` restores the cursor it saved.
            (
                "\x1b[3;4H\x1b[?1049h\x1b[2;3r\x1b[?1049lX\x1b[3;1H\nY",
                "\n   X\nY\n",
                (2, 1),
            ),
            ("\x1b[?47h\x1b[2;3r\x1b[?47l\x1b[3;1H\nX", "\n\nX\n", (2, 1)),
            // `1049` clears the screen, and with it a pending wrap; `47`
            // keeps one, and the next character starts the next row.
            ("abcdefghij\x1b[?1049hX", "         X\n\n\n", (0, 9)),
            ("abcdefghij\x1b[?47hX", "\nX\n\n", (1, 1)),
            // A list naming `2026` with the switch opens or closes the
            // update and switches as the switch alone does, so the region
            // a line feed scrolls and fills (#818) is the one carried, and
            // no row is cleared.
            ("ab\r\nabc\x1b[?1049;2026hX", "\n   X\n\n", (1, 4)),
            ("ab\r\nabc\x1b[?2026;47hX", "\n   X\n\n", (1, 4)),
            (
                "\x1b[3;4H\x1b[?1049;2026h\x1b[2;3r\x1b[?2026;1049lX\x1b[3;1H\nY",
                "\n   X\nY\n",
                (2, 1),
            ),
            (
                "\x1b[2;3r\x1b[?1049;2026h\x1b[?2026l\x1b[3HX\x1b[44m\nY\x1b[0m",
                "\nX\n Y\n",
                (2, 2),
            ),
            // A pending wrap over a blank last column, carried by `47` or
            // put back by the reset of `1049`, stays pending, and on the
            // bottom margin the next character scrolls (#814). The wrap
            // borrows the screen's cursor save to get there: `DECRC` reads
            // the application's save back, after a switch away and back
            // too, and so does the reset of `1049` on the main screen; a
            // save made since replaces it.
            (
                "\x1b[?47h\x1b[2Hmid\x1b[?47l\x1b[4Habcdefghij\x1b[?47hX",
                "mid\n\n\nX",
                (3, 1),
            ),
            (
                "\x1b[2;3r\x1b[2;99Habcdefghijk\x1b7\x1b[S\x1b[?1049lZ",
                "\n\nZ\n",
                (2, 1),
            ),
            (
                "\x1b[?47h\x1b[2;5H\x1b7\x1b[?47l\x1b[4Habcdefghij\x1b[?47h\x1b8X",
                "\n    X\n\n",
                (1, 5),
            ),
            (
                "\x1b[?47h\x1b[2;5H\x1b7\x1b[?47l\x1b[4Habcdefghij\x1b[?47h\x1b[?47l\x1b[?47h\x1b8X",
                "\n    X\n\n",
                (1, 5),
            ),
            (
                "\x1b[?47h\x1b[2;5H\x1b7\x1b[?47l\x1b[4Habcdefghij\x1b[?47h\x1b[3;3H\x1b7\x1b[H\x1b8X",
                "\n\n  X\n",
                (2, 3),
            ),
            (
                "\x1b[2;5H\x1b7\x1b[?47h\x1b[4Habcdefghij\x1b[?47l\x1b[?1049lX",
                "\n    X\n\n",
                (1, 5),
            ),
            (
                "\x1b[2;5H\x1b7\x1b[?47h\x1b[4Habcdefghij\x1b[?47l\x1b[?1049;6lX",
                "X\n\n\n",
                (0, 1),
            ),
        ] {
            let (whole, bytewise) = whole_and_bytewise(4, 10, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        // The report counts from the carried margin under the carried mode.
        let emu = emu_with(b"\x1b[2;3r\x1b[?6h\x1b[?1049h\x1b[2;2H");
        assert_eq!(emu.reported_position(), (1, 1));
        assert_eq!(emu.snapshot().cursor(), (2, 1, true));
    }

    /// At a pending wrap the motions and edits xterm starts from the
    /// cursor's column start from the last column and cancel the wrap
    /// (#814): `CursorUp`, `CursorDown`, `CursorSet` and `CursorBack`
    /// (cursor.c), `InsertChar` and `DeleteChar` (util.c), and the line
    /// feed, `xtermIndex`, all end in `ResetWrap`. vt100 kept the cursor a
    /// column past the last. The tab motions keep the wrap, as xterm's
    /// `set_cur_col` never resets it (tabs.c). One case per row of the
    /// issue's tables, on 5x3.
    #[test]
    fn a_pending_wrap_is_left_from_the_last_column() {
        for (stream, text) in [
            ("\nabcde\x1b[AX", "    X\nabcde\n"),
            ("abcde\x1b[BX", "abcde\n    X\n"),
            ("abcde\x1b[2dX", "abcde\n    X\n"),
            ("abcde\x1b[DX", "abcXe\n\n"),
            ("abcde\x1b[2DX", "abXde\n\n"),
            ("abcde\x08X", "abcXe\n\n"),
            ("abcde\x1b[@X", "abcdX\n\n"),
            ("abcde\x1b[PX", "abcdX\n\n"),
            ("abcde\x1b[3PX", "abcdX\n\n"),
            // The line feed, by every byte xterm takes for one, and `IND`.
            ("abcde\nX", "abcde\n    X\n"),
            ("abcde\x0bX", "abcde\n    X\n"),
            ("abcde\x0cX", "abcde\n    X\n"),
            ("abcde\x1bDX", "abcde\n    X\n"),
            ("abcde\nfghij\nX", "    f\nghij\n    X"),
            // `RI`, and `CNL` and `CPL`, which go to the first column.
            ("\nabcde\x1bMX", "    X\nabcde\n"),
            ("abcde\x1b[EX", "abcde\nX\n"),
            ("\nabcde\x1b[FX", "X\nabcde\n"),
            // `HT` and `CHT` keep the wrap: the next character starts the
            // next row.
            ("abcde\tX", "abcde\nX\n"),
            ("abcde\x1b[IX", "abcde\nX\n"),
            ("abcde\x1b[2IX", "abcde\nX\n"),
            // A carriage return first leaves nothing pending.
            ("abcde\r\nX", "abcde\nX\n"),
            ("abcde\r\x08X", "Xbcde\n\n"),
        ] {
            let (whole, bytewise) = whole_and_bytewise(3, 5, 0, stream.as_bytes());
            assert_eq!(observed(&whole), observed(&bytewise), "{stream:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{stream:?}: {s}");
            assert!(
                s.unsupported().is_empty(),
                "{stream:?}: {:?}",
                s.unsupported()
            );
        }
        // `CBT` counts back from the last column, where xterm keeps the
        // wrap pending on the stop it lands on, which vt100 cannot hold:
        // the cursor lands there with no wrap (LIMITATIONS).
        let s = emu_with_size(3, 10, b"abcdefghij\x1b[ZX").snapshot();
        assert_eq!(s.text(), "abcdefghXj\n\n", "{s}");
        let s = emu_with_size(3, 9, b"abcdefghi\x1b[ZX").snapshot();
        assert_eq!(s.text(), "Xbcdefghi\n\n", "{s}");
    }

    /// A resize keeps a pending wrap, as xterm's `ScreenResize` does: it
    /// clamps the cursor's column with `set_cur_col` and leaves the wrap
    /// flag, so the next character starts the next row (#814). On a wider
    /// screen xterm's cursor stays on the old last column with the wrap
    /// pending, which vt100 cannot hold; it is left a column past the old
    /// last, where vt100 puts it (LIMITATIONS).
    #[test]
    fn a_resize_keeps_a_pending_wrap() {
        for ((rows, cols), text) in [
            ((4, 5), "abcde\nX\n\n"),
            ((2, 5), "abcde\nX"),
            ((3, 4), "abcd\nX\n"),
            ((3, 8), "abcdeX\n\n"),
        ] {
            let mut emu = emu_with_size(3, 5, b"\x1b[41mabcde\x1b[0m");
            emu.set_size(rows, cols);
            feed_all(&mut emu, b"X");
            let s = emu.snapshot();
            assert_eq!(s.text(), text, "{rows}x{cols}: {s}");
            // The last column is drawn again in its own attributes.
            let last = cols.min(5) - 1;
            assert_eq!(
                s.cell(0, last).unwrap().style().bg,
                Color::Indexed(1),
                "{s}"
            );
        }
        // Over a last column the resize left blank, cut from a longer row
        // or from a wide character, the cursor stays on it, and on the
        // bottom row the next character wraps and scrolls, as xterm's does,
        // where it was drawn over the row's first column.
        for (stream, (rows, cols), cursor, text) in [
            (
                "1\r\n2\r\n3\r\n\x1b[4Hab\x1b[4;8HZ",
                (4, 5),
                (3, 4),
                "2\n3\nab\nX",
            ),
            (
                "1\r\n2\r\n3\r\n\x1b[4Habcdef\u{6771}",
                (4, 7),
                (3, 6),
                "2\n3\nabcdef\nX",
            ),
            ("ab\x1b[1;8HZ", (4, 5), (0, 4), "ab\nX\n\n"),
        ] {
            let mut emu = emu_with_size(4, 8, stream.as_bytes());
            emu.set_size(rows, cols);
            let s = emu.snapshot();
            assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}: {s}");
            feed_all(&mut emu, b"X");
            let s = emu.snapshot();
            assert_eq!(s.text(), text, "{stream:?} at {rows}x{cols}: {s}");
        }
        // The wrap borrows the cursor save to get there. `DECRC` still
        // reads what the application saved, moved by a later resize as
        // vt100 moves a save it holds: as if no wrap had been pending.
        let restored = |pending: &[u8]| {
            let mut emu = emu_with_size(4, 8, b"\x1b[4;3H\x1b[1m\x1b7\x1b[0m");
            feed_all(&mut emu, pending);
            emu.set_size(4, 5);
            emu.set_size(3, 5);
            feed_all(&mut emu, b"\x1b8X\x1b8Y");
            let s = emu.snapshot();
            let y = s.find("Y");
            (
                y,
                y.map(|(row, col)| s.cell(row, col).unwrap().style().bold),
            )
        };
        assert_eq!(restored(b"\x1b[4;8HZ"), (Some((2, 2)), Some(true)));
        assert_eq!(restored(b"\x1b[4;8HZ"), restored(b"\x1b[HZ"));
    }

    /// `ops`, pieces of a stream between resizes written `|R<rows>x<cols>|`,
    /// on a 4 by 8 screen fed whole and again a character at a time, as
    /// [`whole_and_bytewise`] feeds a stream; the resizes at the same places.
    fn resized_whole_and_bytewise(scrollback: usize, ops: &str) -> (Vt100Emulator, Vt100Emulator) {
        let new = || Vt100Emulator::new(4, 8, scrollback, crate::graphics::DEFAULT_CAPTURE, false);
        let (mut whole, mut bytewise) = (new(), new());
        for op in ops.split('|') {
            if let Some((rows, cols)) = op.strip_prefix('R').and_then(|size| size.split_once('x')) {
                let (rows, cols) = (rows.parse().unwrap(), cols.parse().unwrap());
                whole.set_size(rows, cols);
                bytewise.set_size(rows, cols);
                continue;
            }
            feed_all(&mut whole, op.as_bytes());
            let mut buf = [0; 4];
            for ch in op.chars() {
                feed_all(&mut bytewise, ch.encode_utf8(&mut buf).as_bytes());
            }
        }
        (whole, bytewise)
    }

    /// Each case's text and cursor after its `ops` (see
    /// [`resized_whole_and_bytewise`]), whole and a character at a time.
    fn assert_resized_cases(cases: &[(usize, &str, &str, (u16, u16))]) {
        for &(scrollback, ops, text, (row, col)) in cases {
            let (whole, bytewise) = resized_whole_and_bytewise(scrollback, ops);
            assert_eq!(observed(&whole), observed(&bytewise), "{ops:?}");
            let s = whole.snapshot();
            assert_eq!(s.text(), text, "{ops:?}: {s}");
            assert_eq!(s.cursor(), (row, col, true), "{ops:?}: {s}");
        }
    }

    /// A cursor saved at a pending wrap keeps it across a resize, as
    /// xterm's does: `CursorSave` records the wrap flag (cursor.c 408),
    /// `ScreenResize` leaves the save alone, and `CursorRestoreFlags` puts
    /// the flag back after `CursorSet` (cursor.c 494). So the next
    /// character after `DECRC` starts the row after the save's, scrolling
    /// on the bottom row. vt100 holds such a save a column past the last,
    /// which its resize cut to the last column, or left mid-row on a wider
    /// screen, and the character was drawn there. `DECSC` at a pending
    /// wrap, and the save `DECSTR` makes there, whose character went on the
    /// top row (#803); on a screen narrower, shorter, taller, wider, and
    /// shorter and narrower at once; with the resize inside the `DECRC`;
    /// and resized again after a `DECRC`. The save moves with its row as
    /// vt100 moves it.
    #[test]
    fn a_save_at_a_pending_wrap_keeps_it_across_a_resize() {
        assert_resized_cases(&[
            (0, "\x1b[4;99HQ\x1b7|R4x5|\x1b8X", "\n\n\nX", (3, 1)),
            (0, "\x1b[4;99HQ\x1b7|R3x8|\x1b8X", "\n       Q\nX", (2, 1)),
            (
                0,
                "\x1b[4;99HQ\x1b7|R6x8|\x1b8X",
                "\n\n\n       Q\nX\n",
                (4, 1),
            ),
            (
                0,
                "\x1b[4;99HQ\x1b7|R4x10|\x1b8X",
                "\n\n       Q\nX",
                (3, 1),
            ),
            (0, "\x1b[4;99HQ\x1b7|R3x5|\x1b8X", "\n\nX", (2, 1)),
            (0, "\x1b[4;99HQ\x1b7\x1b|R4x5|8X", "\n\n\nX", (3, 1)),
            (0, "\x1b[2;99HQ\x1b7\x1b[H|R4x5|\x1b8X", "\n\nX\n", (2, 1)),
            (
                0,
                "\x1b[2;99HQ\x1b7\x1b[H|R4x10|\x1b8X",
                "\n       Q\nX\n",
                (2, 1),
            ),
            (
                0,
                "\x1b[4;99HQ\x1b7|R4x5|\x1b8\x1b[H|R4x10|\x1b8X",
                "\n\n\nX",
                (3, 1),
            ),
            (0, "\x1b[4;99HQ\x1b[!p|R4x5|\x1b8X", "\nX\n\n", (1, 1)),
            (0, "\x1b[4;99HQ\x1b[!p|R3x8|\x1b8X", "\nX\n       Q", (1, 1)),
            (
                0,
                "\x1b[4;99HQ\x1b[!p|R6x8|\x1b8X",
                "\nX\n\n       Q\n\n",
                (1, 1),
            ),
            (
                0,
                "\x1b[4;99HQ\x1b[!p|R4x10|\x1b8X",
                "\nX\n\n       Q",
                (1, 1),
            ),
            (0, "\x1b[4;99HQ\x1b[!p|R2x5|\x1b8X", "\nX", (1, 1)),
        ]);
    }

    /// The same for a save made on the screen not on display at the
    /// resize. The main screen's save `CSI ? 1049 h` made at a pending
    /// wrap comes back pending at `CSI ? 1049 l` (charproc.c 7732-7741),
    /// moved down with its row by the rows a taller screen pulls back out
    /// of history, as xterm's `AdjustSavedCursor` moves it (cursor.c
    /// 380-392). The alternate screen's save, behind the main one, comes
    /// back pending at `CSI ? 47 h`, on the row its text moved to; and so
    /// does the save `DECSTR` made there, which `CSI ? 1049 h` makes again,
    /// with or without a resize, before it or after. A list naming `6`
    /// before `1049` homes the cursor before the save, which is then not
    /// pending, as in xterm, where `DECOM` homes it (charproc.c 7598-7601).
    #[test]
    fn a_save_at_a_pending_wrap_behind_the_other_screen_keeps_it_across_a_resize() {
        let decstr = "\x1b[?1049h\x1b[4;99HQ\x1b[!p\x1b[?1049l";
        assert_resized_cases(&[
            (
                0,
                "\x1b[2;99HQ\x1b[?1049h|R4x5|\x1b[?1049lX",
                "\n\nX\n",
                (2, 1),
            ),
            (
                0,
                "\x1b[2;99HQ\x1b[?1049h|R4x10|\x1b[?1049lX",
                "\n       Q\nX\n",
                (2, 1),
            ),
            (
                5,
                "a\r\nb\r\nc\r\nd\r\ne\r\nf\x1b[4;99HQ\x1b[?1049h|R6x8|\x1b[?1049lX",
                "b\nc\nd\ne\nf      Q\nX",
                (5, 1),
            ),
            (
                0,
                "\x1b[?47h\x1b[2;99HQ\x1b7\x1b[4;1H\x1b[?47l|R3x8|\x1b[?47h\x1b8X",
                "       Q\nX\n",
                (1, 1),
            ),
            (0, &format!("{decstr}\x1b[?1049h\x1b8X"), "\nX\n\n", (1, 1)),
            (
                0,
                &format!("{decstr}|R4x5|\x1b[?1049h\x1b8X"),
                "\nX\n\n",
                (1, 1),
            ),
            (
                0,
                &format!("{decstr}\x1b[?1049h|R4x5|\x1b8X"),
                "\nX\n\n",
                (1, 1),
            ),
            (
                0,
                "\x1b[2;99HQ\x1b[?6;1049h|R4x5|\x1b[?1049lX",
                "X\n\n\n",
                (0, 1),
            ),
        ]);
    }

    /// The alternate screen's save, made again at `CSI ? 1049 h`, is
    /// brought onto the last column when a narrower screen has cut it, as
    /// xterm's `CursorSet` brings back its `sc[1]`, which `ScreenResize`
    /// leaves alone (cursor.c 484-494). Brought to the column past the
    /// last, it was made pending wrap, and the next character started the
    /// next row. One that fits is made where it was.
    #[test]
    fn the_alternate_screen_s_save_cut_by_a_resize_is_not_made_pending() {
        let saved = |at: &str| format!("\x1b[?1049h{at}\x1b7\x1b[?1049l|R4x5|\x1b[?1049h\x1b8X");
        assert_resized_cases(&[
            (0, &saved("\x1b[1;7H"), "    X\n\n\n", (0, 4)),
            (0, &saved("\x1b[2;5H"), "\n    X\n\n", (1, 4)),
            (0, &saved("\x1b[2;3H"), "\n  X\n\n", (1, 3)),
        ]);
    }

    /// A save not pending wrap is moved by a resize as vt100 moves it, onto
    /// the last column at most, where xterm's `CursorSet` puts it back: a
    /// save on the last column is not pending, though on the narrower
    /// screen it has the column a save pending wrap is cut to. A save whose
    /// slot the first resize lends to the cursor's own wrap over a blank
    /// last column is moved by the second the same way, or kept pending
    /// wrap if it was.
    #[test]
    fn a_save_not_pending_wrap_is_moved_as_before_by_a_resize() {
        assert_resized_cases(&[
            (0, "\x1b[2;3H\x1b7\x1b[H|R4x5|\x1b8X", "\n  X\n\n", (1, 3)),
            (
                0,
                "\x1b[2;3H\x1b7\x1b[4;8HZ|R4x5|R3x5|\x1b8X",
                "  X\n\n",
                (0, 3),
            ),
            (0, "\x1b[2;8H\x1b7\x1b[H|R4x5|\x1b8X", "\n    X\n\n", (1, 4)),
            (
                0,
                "\x1b[2;8H\x1b7\x1b[H|R4x10|\x1b8X",
                "\n       X\n\n",
                (1, 8),
            ),
            (
                0,
                "\x1b[2;99HQ\x1b7\x1b[4;8HZ|R4x5|R6x5|\x1b8X",
                "\n\nX\n\n\n",
                (2, 1),
            ),
        ]);
    }

    /// Random short streams of the motions and edits the emulator carries
    /// out itself (#814, #820, #821, #822), mixed with text, wide
    /// characters, controls and SGR, fed whole and a character at a time:
    /// no screen may depend on where a read split. Ignored for its run
    /// time; `cargo test -- --ignored motions_never_depend` runs it.
    #[test]
    #[ignore = "a bounded random search, run by hand"]
    fn motions_never_depend_on_the_split() {
        const PIECES: &[&str] = &[
            "abcde",
            "x",
            "\u{6f22}",
            "\r",
            "\n",
            "\r\n",
            "\x1b[41m",
            "\x1b[0m",
            "\x1b[2G",
            "\x1b[5G",
            "\x1b[@",
            "\x1b[2@",
            "\x1b[3;2H",
            "\x1b[2;3r",
            "\x1b[3;3r",
            "\x1b[r",
            "\x1b[?6h",
            "\x1b[?6l",
            "\x1b[3A",
            "\x1b[3B",
            "\x1b[2E",
            "\x1b[2F",
            "\x1b[2d",
            "\x1b[9d",
            "\x1bM",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?47h",
            "\x1b[?47l",
            "\x1b7",
            "\x1b8",
            "abcdef",
            "\x08",
            "\t",
            "\x0b",
            "\x1bD",
            "\x1b[D",
            "\x1b[2P",
            "\x1b[I",
            "\x1b[Z",
            "\x1b[K",
        ];
        let mut seed: u64 = 0x0814_0820_0821_0822;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % n
        };
        for case in 0..4000 {
            let stream: String = (0..12).map(|_| PIECES[next(PIECES.len())]).collect();
            let (whole, bytewise) = whole_and_bytewise(4, 6, 2, stream.as_bytes());
            assert_eq!(
                observed(&whole),
                observed(&bytewise),
                "case {case}: {stream:?}"
            );
        }
    }
}
