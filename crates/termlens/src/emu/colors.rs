//! The colours of an SGR in the spellings `vt100` misreads, rewritten into
//! ones it reads right before it gets them.
//!
//! An application may write a colour with semicolons, with colons, or with
//! both, and may leave values out. xterm reads all of these forms and goes on
//! after one that is no colour; vt100 reads two of them and gives the rest of
//! the sequence up at the others. So every complete plain SGR is held until
//! its last byte is there, and put into a form both read alike. Everything
//! else passes through as it came.

use std::borrow::Cow;

use super::seq::run_within;

/// Where the rewriter is in the byte stream. Only enough to recognize a
/// complete plain SGR; everything else passes through untouched, but for
/// what arrives inside an escape and is no part of it — see
/// [`feed`](ColorNormalizer::feed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    /// Inside a CSI, and whether it is a plain one so far, with nothing in
    /// it but what [`plain_param`] takes.
    Csi {
        plain: bool,
    },
    /// Inside a plain CSI longer than [`CSI_HOLD_MAX`], whose parameters
    /// are held in vte's own form from there on — see [`LongParams`].
    CsiLong(LongParams),
}

/// The most bytes of one CSI the rewriter holds as written, from its `ESC [`
/// on, while it waits for the final byte that says whether it is an SGR.
///
/// The whole sequence used to be held, so a CSI that no final byte ended
/// grew `pending` with the child's output (#730). Past this a CSI that is
/// still plain digits and separators is held as vte holds it, and any
/// other passes through as it came. No SGR an application writes comes
/// near it: 32 parameters of three digits each, the most vte reads, are
/// 130 bytes.
const CSI_HOLD_MAX: usize = 256;

/// The parameter values vte stores for one CSI. It ignores every digit and
/// separator after them, and vt100 dispatches the sequence on those it
/// kept.
pub(super) const VTE_MAX_PARAMS: usize = 32;

/// A byte of a plain SGR's parameters: a digit, or the separator of two
/// parameters or of two sub-parameters. Anything else between `ESC [` and
/// the `m` (a private prefix, an intermediate) makes the sequence
/// something other than an SGR.
fn plain_param(b: u8) -> bool {
    // The digits, `:` and `;`, which follow each other in ASCII.
    matches!(b, b'0'..=b';')
}

/// A plain CSI past [`CSI_HOLD_MAX`], read as vte reads it: each value
/// saturated at `u16::MAX`, and nothing after the 32nd. What stays in
/// `pending` is the same parameters written short (`ESC [`, then each
/// stored value and the separator after it), so the parser reads the
/// sequence the application wrote and the rewrite sees the values the
/// parser will, in at most 193 bytes however long the sequence runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LongParams {
    /// Values vte has stored: one for each separator so far.
    stored: usize,
    /// The value being read, or `None` before its first digit.
    current: Option<u16>,
}

impl LongParams {
    /// Rewrite `pending`, a plain CSI as written, into the short form.
    fn compact(pending: &mut Vec<u8>) -> Self {
        let params = pending.split_off(2);
        let mut long = Self {
            stored: 0,
            current: None,
        };
        for b in params {
            long.step(pending, b);
        }
        long
    }

    /// Read one more plain parameter byte.
    fn step(&mut self, pending: &mut Vec<u8>, b: u8) {
        if self.stored == VTE_MAX_PARAMS {
            return;
        }
        if b.is_ascii_digit() {
            let value = self.current.unwrap_or(0);
            self.current = Some(value.saturating_mul(10).saturating_add(u16::from(b - b'0')));
            return;
        }
        self.write_current(pending);
        self.stored += 1;
        // The separator after the 32nd value is left off: without it the
        // final byte stores that value instead, the same parameters
        // either way, where `rewrite_sgr` would read one more, empty, and
        // take it for a reset.
        if self.stored < VTE_MAX_PARAMS {
            pending.push(b);
        }
    }

    /// The short form complete, for the final byte to follow: the value
    /// being read written after the stored ones, unless vte has no room
    /// left for it.
    fn finish(mut self, pending: &mut Vec<u8>) {
        if self.stored < VTE_MAX_PARAMS {
            self.write_current(pending);
        }
    }

    /// The short form left for the parser to read the rest of the sequence
    /// as it comes. With all 32 values stored, the separator that
    /// [`step`](Self::step) left off goes back on, so the parser has no
    /// room left either and ignores the digits that follow, as it would
    /// have; without it they would be appended to the 32nd value.
    fn flush(self, pending: &mut Vec<u8>) {
        if self.stored == VTE_MAX_PARAMS {
            pending.push(b';');
        } else {
            self.finish(pending);
        }
    }

    fn write_current(&mut self, pending: &mut Vec<u8>) {
        if let Some(value) = self.current.take() {
            pending.extend_from_slice(value.to_string().as_bytes());
        }
    }
}

/// Rewrites the SGR colour forms `vt100` misreads into ones it reads right:
/// colon-form extended colours into the semicolon form it understands, and
/// a semicolon-form underline colour into one colon parameter it skips. It
/// holds a complete plain SGR only, and emits every other sequence
/// unchanged.
pub(super) struct ColorNormalizer {
    state: State,
    /// Bytes held back while this might be a plain SGR, never more than
    /// [`CSI_HOLD_MAX`] of them. They always go out in the end, so no byte
    /// that shapes the grid is ever lost.
    pending: Vec<u8>,
    /// How many bytes at the front of `pending` have gone out already: the
    /// introducer, `ESC` or `ESC [`, emitted ahead of a C0 control that
    /// arrived inside the sequence (see [`feed`](Self::feed)). Never more
    /// than two.
    sent: usize,
    /// The SGRs of the last [`feed`](Self::feed) whose record vt100 would
    /// write in another form than the application's — see
    /// [`take_written`](Self::take_written).
    written: Vec<(usize, String)>,
}

impl ColorNormalizer {
    pub(super) fn new() -> Self {
        Self {
            state: State::Ground,
            pending: Vec::new(),
            sent: 0,
            written: Vec::new(),
        }
    }

    /// `bytes` with every complete plain SGR in the form
    /// [`normalize_for_grid`] gives it, and everything else as it came, but
    /// for the parameters of a CSI past [`CSI_HOLD_MAX`], which are written
    /// short ([`LongParams`]), and for what arrives inside an escape and is
    /// no part of it. Held-back bytes carry over to the next call, so a
    /// sequence split across reads is neither lost nor half rewritten.
    ///
    /// What is no part of an escape is a C0 control, which vte executes where
    /// it stands and then goes on with the escape, as xterm does; only CAN,
    /// SUB and ESC end one. A control goes out at once, so its effect is as
    /// soon as vte's, but behind the introducer, whose `ESC` may be ending a
    /// string the parser is in and must reach it first; `sent` counts the
    /// introducer bytes that went out with it, and the rest of the sequence is
    /// held and rewritten as ever (#755). DEL and the bytes from 0x80 are
    /// ignored inside an escape, and left out.
    pub(super) fn feed<'b>(&mut self, bytes: &'b [u8]) -> Cow<'b, [u8]> {
        self.written.clear();
        if self.state == State::Ground && !bytes.contains(&0x1b) {
            // Nothing but text.
            return Cow::Borrowed(bytes);
        }
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut next = 0;
        while next < bytes.len() {
            // Two kinds of bytes come in runs, and a run is copied at once:
            // what is outside every sequence, and the parameters of a CSI,
            // short of the one that reaches the bound.
            let rest = &bytes[next..];
            let run = match self.state {
                State::Ground => {
                    let run = before_esc(rest);
                    out.extend_from_slice(&rest[..run]);
                    run
                }
                State::Csi { .. } => {
                    let free = (CSI_HOLD_MAX - 1).saturating_sub(self.pending.len());
                    let run = run_within(&rest[..rest.len().min(free)], b'0', b';');
                    self.pending.extend_from_slice(&rest[..run]);
                    run
                }
                State::Esc | State::CsiLong(_) => 0,
            };
            next += run;
            if run > 0 {
                continue;
            }
            let b = bytes[next];
            next += 1;
            // An ESC anywhere abandons whatever was being collected and starts
            // a new sequence, so the held bytes were not an SGR.
            if b == 0x1b {
                if let State::CsiLong(long) = self.state {
                    long.flush(&mut self.pending);
                }
                self.release(&mut out);
                self.pending.push(b);
                self.state = State::Esc;
                continue;
            }
            if self.state != State::Ground {
                match b {
                    // CAN and SUB end the sequence, below.
                    0x18 | 0x1a => {}
                    // Any other control is carried out where it stands.
                    0x00..=0x1f => {
                        let introducer = self.pending.len().min(2);
                        out.extend_from_slice(&self.pending[self.sent..introducer]);
                        self.sent = introducer;
                        out.push(b);
                        continue;
                    }
                    // DEL and the bytes from 0x80, which vte ignores there.
                    0x7f..=0xff => continue,
                    _ => {}
                }
            }
            match self.state {
                State::Ground => out.push(b),
                State::Esc => {
                    self.pending.push(b);
                    if b == b'[' {
                        self.state = State::Csi { plain: true };
                    } else {
                        self.release(&mut out);
                        self.state = State::Ground;
                    }
                }
                State::Csi { plain } => {
                    self.pending.push(b);
                    match b {
                        // Parameter and intermediate bytes: keep collecting,
                        // as far as the bound.
                        0x20..=0x3f => {
                            let plain = plain && plain_param(b);
                            self.state = State::Csi { plain };
                            if self.pending.len() >= CSI_HOLD_MAX {
                                if plain {
                                    let long = LongParams::compact(&mut self.pending);
                                    self.state = State::CsiLong(long);
                                } else {
                                    // Not an SGR, whatever ends it: the rest
                                    // passes through as it comes.
                                    self.release(&mut out);
                                    self.state = State::Ground;
                                }
                            }
                        }
                        // Final byte: an SGR is rewritten, anything else
                        // passes through.
                        0x40..=0x7e => {
                            self.state = State::Ground;
                            self.dispatch(b == b'm' && plain, &mut out);
                        }
                        // CAN or SUB, which abort the sequence: what was held
                        // goes out as it came, and vte ends it there.
                        _ => {
                            self.release(&mut out);
                            self.state = State::Ground;
                        }
                    }
                }
                State::CsiLong(mut long) => {
                    if plain_param(b) {
                        long.step(&mut self.pending, b);
                        self.state = State::CsiLong(long);
                        continue;
                    }
                    self.state = State::Ground;
                    if (0x40..=0x7e).contains(&b) {
                        long.finish(&mut self.pending);
                        self.pending.push(b);
                        self.dispatch(b == b'm', &mut out);
                    } else {
                        // As in a CSI held whole: what was read goes out, and
                        // the rest of the sequence passes through as it comes.
                        // The parser is in the same state either way, since
                        // the short form holds the same parameters.
                        long.flush(&mut self.pending);
                        self.pending.push(b);
                        self.release(&mut out);
                    }
                }
            }
        }
        Cow::Owned(out)
    }

    /// Emit what `pending` holds and has not sent, as it stands, and start
    /// over.
    fn release(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.pending[std::mem::take(&mut self.sent)..]);
        self.pending.clear();
    }

    /// Emit the CSI in `pending`, which is complete: rewritten if it is a
    /// plain `sgr` that [`normalize_for_grid`] has a form for, as it stands
    /// otherwise, either way but for the `sent` bytes of its introducer that
    /// are out already. Every rewritten form begins with the same `ESC [`.
    fn dispatch(&mut self, sgr: bool, out: &mut Vec<u8>) {
        let seq = &self.pending[..];
        let sent = std::mem::take(&mut self.sent);
        let params = &seq[2..seq.len() - 1];
        let rewritten = if sgr {
            normalize_for_grid(params)
        } else {
            None
        };
        out.extend_from_slice(&rewritten.as_deref().unwrap_or(seq)[sent..]);
        if sgr && (rewritten.is_some() || params.contains(&b':')) {
            // Digits, `;` and `:` only.
            let shape = format!("^[[{}m", String::from_utf8_lossy(params));
            self.written.push((out.len() - 1, shape));
        }
        // Emptied and not given away: most of what an application writes may
        // be SGRs, and the next is held in the same memory.
        self.pending.clear();
    }

    /// Each SGR the last [`feed`](Self::feed) put out whose record would
    /// not be the application's own: the offset of its final byte in what
    /// the feed returned, and the entry `unsupported()` should list for
    /// it, as written. That is an SGR this normalizer rewrote, which vt100
    /// reports as rewritten, `58;5;1` as `58:5:1` (#579), and one with a
    /// sub-parameter, whose empty values vte hands on as 0.
    pub(super) fn take_written(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.written)
    }
}

/// How many bytes of `bytes` come before its first ESC, which may be none.
fn before_esc(bytes: &[u8]) -> usize {
    let mut run = 0;
    while run < bytes.len() && bytes[run] != 0x1b {
        run += 1;
    }
    run
}

/// The plain SGR with these parameters in the form `vt100` reads right, or
/// `None` to pass it through unchanged.
///
/// Two forms need it. An extended colour (`38`, `48`) written with
/// sub-parameters becomes the semicolon form, in every spelling xterm's
/// `parse_extended_colors` reads (charproc.c 2122-2165): all of it in one
/// parameter (`38:5:n`, `38:2:r:g:b`, `38:2:id:r:g:b` with a colour-space
/// id, which xterm skips, empty or not), or the form and its values in the
/// parameter after `38` (`38;5:n`, `38;2:r:g:b`, `38;2:id:r:g:b`). vt100
/// reads only `38:5:n`, `38:2:r:g:b` and the semicolon form: it ignored the
/// other one-parameter spellings, and for the two-parameter ones it gave up
/// on the whole SGR, so `38;5:100;1;4` lost the bold and the underline too.
/// A two-parameter spelling xterm takes no colour from (another form, a
/// value missing) becomes one parameter, `38:3:1`, which vt100 skips as
/// xterm skips the two, and records as not carried out, as it does the
/// same colour written in one parameter. And an underline colour (`58`),
/// which vt100 does not model, in the semicolon form (`58;5;n`,
/// `58;2;r;g;b`) becomes one colon parameter (`58:5:n`): vt100 reads
/// parameters one at a time, so it took the arguments for attributes —
/// `58;5;1` was blink and bold, and `58;5;0` a reset. As one parameter it
/// is skipped whole, and the sequence is still recorded as one nobody
/// honoured (#579). crossterm writes the semicolon form for
/// `SetUnderlineColor`.
///
/// A `38` or `48` with another form than `5` or `2` in the next parameter
/// becomes one parameter with it, `38:1` for `38;1`: xterm takes no colour,
/// drops the form alone and goes on after it (`extended_colors_limit`, the
/// values a form needs, is 0), and vt100 gave up on the rest of the SGR
/// (#956). Codes and forms are compared as numbers, `05` being `5`, and the
/// values of a colour are passed over with it, so that none is read as a
/// code of its own: `38;2;58;5;9` is a colour with a 58 in it.
///
/// And an extended colour (`38`, `48`, in either form) with an index or a
/// channel past 255 is dropped. vt100 returns from the whole SGR when a
/// value does not fit a byte, so every parameter after it was lost: in
/// `38;5;256;1` the bold. xterm's `parse_extended_colors` (charproc.c
/// 2122) consumes the colour's values, leaves the colour as it was when
/// one is out of range (`okIndexedColor`, and its `< 256` checks for a
/// channel), and goes on to the next parameter (#823). An SGR with nothing
/// left becomes [`SGR_IGNORED`], which no parser carries out: an empty one
/// would be a reset.
fn normalize_for_grid(params: &[u8]) -> Option<Vec<u8>> {
    // The common case, checked without allocating: no form is here.
    if !misread_by_vt100(params) {
        return None;
    }

    let groups: Vec<&[u8]> = params.split(|&b| b == b';').collect();
    let mut normalized = Vec::with_capacity(groups.len());
    let mut changed = false;
    let mut next = 0;
    while next < groups.len() {
        let at = next;
        let group = groups[at];
        next += 1;
        let form = groups.get(next).filter(|_| !group.contains(&b':'));
        match (value(group), form) {
            // An underline colour and its values, as one parameter.
            (58, Some(form)) if !form.contains(&b':') => {
                if let Some(values) = colour_values(form) {
                    next = (next + 1 + values).min(groups.len());
                    normalized.push(groups[at..next].join(&b':'));
                    changed = true;
                    continue;
                }
            }
            // The form and its values as the sub-parameters of the next
            // parameter, which xterm reads as one colour with the `38`.
            (38 | 48, Some(form)) if form.contains(&b':') => {
                next += 1;
                changed = true;
                let parts: Vec<&[u8]> = form.split(|&b| b == b':').collect();
                match sub_parameter_colour(&parts, 0) {
                    Some(Ok(values)) => {
                        normalized.push(group.to_vec());
                        normalized.extend(values.into_iter().map(<[u8]>::to_vec));
                    }
                    Some(Err(())) => {}
                    None => normalized.push([group, *form].join(&b':')),
                }
                continue;
            }
            (38 | 48, Some(form)) => {
                next += 1;
                let Some(values) = colour_values(form) else {
                    // No colour: xterm drops the form and goes on (#956).
                    normalized.push([group, *form].join(&b':'));
                    changed = true;
                    continue;
                };
                let values = &groups[next..(next + values).min(groups.len())];
                if values.iter().any(|v| past_a_byte(v)) {
                    next += values.len();
                    changed = true;
                    continue;
                }
                // One with a sub-parameter is no value, and is looked at as
                // a parameter of its own.
                next += values.iter().take_while(|v| !v.contains(&b':')).count();
                normalized.extend(groups[at..next].iter().map(|g| g.to_vec()));
                continue;
            }
            _ => {}
        }
        let parts: Vec<&[u8]> = group.split(|&b| b == b':').collect();
        let colour = match value(group) {
            38 | 48 => sub_parameter_colour(&parts, 1),
            _ => None,
        };
        match colour {
            Some(Ok(values)) => {
                normalized.push(parts[0].to_vec());
                normalized.extend(values.into_iter().map(<[u8]>::to_vec));
                changed = true;
            }
            // A value past a byte, which xterm drops the colour for.
            Some(Err(())) => changed = true,
            // Not a colour xterm reads, which vt100 ignores and goes on.
            None => normalized.push(group.to_vec()),
        }
    }
    if !changed {
        return None;
    }
    if normalized.is_empty() {
        return Some(SGR_IGNORED.to_vec());
    }

    let mut out = Vec::with_capacity(params.len() + 3);
    out.extend_from_slice(b"\x1b[");
    for (index, group) in normalized.iter().enumerate() {
        if index > 0 {
            out.push(b';');
        }
        out.extend_from_slice(group);
    }
    out.push(b'm');
    Some(out)
}

/// The colour xterm reads from an extended colour's sub-parameters, as
/// `parse_extended_colors` reads them (charproc.c 2122-2165): `parts` from
/// the form (`5` or `2`) at `form` on, the `38` before it when it is the
/// first. The values follow the form, but when there are more of them
/// than xterm expects the first is a colour-space id, and skipped: more
/// than four sub-parameters after a `38`, or three after a form in the
/// parameter that follows one. An empty value is 0, as xterm stores it.
///
/// `Some(Ok)` holds the form and its values in order, `Some(Err)` says a
/// value is past a byte, which xterm drops the colour for, and `None` that
/// xterm reads no colour at all: another form, or a value missing.
fn sub_parameter_colour<'a>(parts: &[&'a [u8]], form: usize) -> Option<Result<Vec<&'a [u8]>, ()>> {
    let need = colour_values(parts.get(form)?)?;
    // Sub-parameters after the first of the parameter they are in.
    let have = parts.len() - 1;
    let first = form + 1 + usize::from(have > form + 3);
    let values = parts.get(first..first + need)?;
    if values.iter().any(|v| past_a_byte(v)) {
        return Some(Err(()));
    }
    let mut colour = vec![parts[form]];
    colour.extend_from_slice(values);
    Some(Ok(colour))
}

/// What stands in for an SGR [`normalize_for_grid`] leaves no parameter
/// of: an intermediate, then a parameter byte, which vte takes for a
/// malformed sequence and ignores up to the final byte, with no dispatch
/// and so no callback, as the emulator's stand-in for `REP` is. It begins
/// with the `ESC [` every rewritten form begins with, so its ESC still
/// does whatever structural work the original's did.
const SGR_IGNORED: &[u8] = b"\x1b[ 0m";

/// The value vte would report for a parameter: its first sub-parameter,
/// with an empty one meaning zero.
fn value(group: &[u8]) -> u32 {
    let first = group.split(|&b| b == b':').next().unwrap_or(b"");
    // Saturating: a parameter longer than u32 is not one we map.
    first.iter().fold(0u32, |acc, &d| {
        acc.saturating_mul(10).saturating_add(u32::from(d - b'0'))
    })
}

/// How many values follow an extended colour's form: one index after `5`,
/// and three channels after `2`. `None` for any other, which xterm needs no
/// value for and reads no colour from (`extended_colors_limit`,
/// charproc.c 2120).
fn colour_values(form: &[u8]) -> Option<usize> {
    match value(form) {
        5 => Some(1),
        2 => Some(3),
        _ => None,
    }
}

/// Whether a parameter, digits only, is past what a byte holds: an index
/// or a channel vt100 gives up on the SGR for. An empty one is 0. One with
/// a sub-parameter is not a value at all, and is left alone.
fn past_a_byte(group: &[u8]) -> bool {
    !group.contains(&b':') && value(group) > u32::from(u8::MAX)
}

/// Whether [`normalize_for_grid`] may have something to rewrite in
/// `params`, checked without allocating: a sub-parameter, an underline
/// colour, or an extended colour of another form or with an index or a
/// channel past 255.
fn misread_by_vt100(params: &[u8]) -> bool {
    if params.contains(&b':') {
        return true;
    }
    if !params.contains(&b'8') {
        // No 38, 48 or 58.
        return false;
    }
    let mut at = 0;
    while let Some(code) = next_value(params, &mut at) {
        match code {
            58 => return true,
            38 | 48 => {}
            _ => continue,
        }
        let values = match next_value(params, &mut at) {
            None => return false,
            Some(5) => 1,
            Some(2) => 3,
            Some(_) => return true,
        };
        for _ in 0..values {
            if next_value(params, &mut at).is_some_and(|value| value > u32::from(u8::MAX)) {
                return true;
            }
        }
    }
    false
}

/// The value of the parameter that begins at `at`, which is moved to the next
/// one, or `None` past the last. An empty one is 0, and no parameters at all
/// are one empty one. For parameters without sub-parameters.
fn next_value(params: &[u8], at: &mut usize) -> Option<u32> {
    if *at > params.len() {
        return None;
    }
    let digits = run_within(&params[*at..], b'0', b'9');
    let mut value = 0u32;
    for &digit in &params[*at..*at + digits] {
        // As in `value`.
        value = value
            .saturating_mul(10)
            .saturating_add(u32::from(digit - b'0'));
    }
    *at += digits + 1;
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the rewriter makes of `bytes`, as a readable string.
    fn normalized(bytes: &[u8]) -> String {
        let mut colors = ColorNormalizer::new();
        let mut out = colors.feed(bytes).into_owned();
        // Anything still held at the end of the stream is not a complete SGR.
        out.extend_from_slice(&colors.pending[colors.sent..]);
        String::from_utf8_lossy(&out).replace('\x1b', "E")
    }

    #[test]
    fn anything_that_is_not_a_plain_sgr_passes_through_verbatim() {
        for seq in [
            &b"\x1b[?2026h"[..],
            &b"\x1b[2J"[..],
            &b"\x1b[H"[..],
            &b"\x1b[3;7Hhi"[..],
            &b"\x1b[?25l"[..],
            &b"\x1b[>4;2m"[..], // private-prefix 'm': XTMODKEYS, not SGR
            &b"\x1b[4$p"[..],   // intermediate byte
            &b"\x1b]0;title\x07"[..],
            &b"\x1b7\x1b8"[..],
            &b"plain text\r\n\t"[..],
        ] {
            assert_eq!(normalized(seq), readable(seq), "{}", readable(seq));
        }
    }

    #[test]
    fn a_semicolon_underline_colour_becomes_one_colon_parameter() {
        // vt100 reads parameters one at a time and has no SGR 58, so its
        // arguments must not reach it as parameters of their own (#579).
        assert_eq!(normalized(b"\x1b[58;5;1m"), "E[58:5:1m");
        assert_eq!(normalized(b"\x1b[4;58;2;0;1;7;31m"), "E[4;58:2:0:1:7;31m");
        // Truncated: what is there is still one parameter.
        assert_eq!(normalized(b"\x1b[58;5m"), "E[58:5m");
        // Already one parameter, a 58 with no colour form after it, and a
        // reset of the underline colour: nothing to group.
        for seq in [
            &b"\x1b[58:5:1m"[..],
            b"\x1b[58m",
            b"\x1b[58;3m",
            b"\x1b[59m",
            b"\x1b[1;5m",
        ] {
            assert_eq!(
                normalized(seq),
                String::from_utf8_lossy(seq).replace('\x1b', "E")
            );
        }
    }

    /// vt100 gives up on the whole SGR at a value past a byte, so the
    /// colour is dropped and the rest kept, as xterm keeps it (#823).
    #[test]
    fn an_extended_colour_past_a_byte_is_dropped_and_the_rest_kept() {
        assert_eq!(normalized(b"\x1b[38;5;256;1m"), "E[1m");
        assert_eq!(normalized(b"\x1b[1;38;2;0;300;0;4m"), "E[1;4m");
        assert_eq!(normalized(b"\x1b[48;5;99999;38;5;9m"), "E[38;5;9m");
        assert_eq!(normalized(b"\x1b[38:5:256;1m"), "E[1m");
        assert_eq!(normalized(b"\x1b[38:2::0:0:256;4m"), "E[4m");
        assert_eq!(normalized(b"\x1b[38;2;300m"), "E[ 0m");
        // Nothing left: no parser carries the stand-in out, where an
        // empty SGR would be a reset.
        assert_eq!(normalized(b"\x1b[38;5;256m"), "E[ 0m");
        // In range, at the edge, and a 5 that is no colour's argument.
        for seq in [
            &b"\x1b[38;5;255;1m"[..],
            b"\x1b[48;2;255;255;255m",
            b"\x1b[1;5;256m",
        ] {
            assert_eq!(
                normalized(seq),
                String::from_utf8_lossy(seq).replace('\x1b', "E")
            );
        }
    }

    /// A form other than `5` or `2` goes with the `38` or `48` before it,
    /// in one parameter vt100 skips, and the values of a colour that is one
    /// go with it too, whatever they would be as codes (#956).
    #[test]
    fn a_colour_of_another_form_becomes_one_parameter_with_it() {
        assert_eq!(normalized(b"\x1b[38;1;31m"), "E[38:1;31m");
        assert_eq!(normalized(b"\x1b[1;38;m"), "E[1;38:m");
        assert_eq!(normalized(b"\x1b[38;3;256m"), "E[38:3;256m");
        assert_eq!(normalized(b"\x1b[4;48;;1m"), "E[4;48:;1m");
        assert_eq!(normalized(b"\x1b[38;48;5;1m"), "E[38:48;5;1m");
        assert_eq!(normalized(b"\x1b[058;05;3;1m"), "E[058:05:3;1m");
        assert_eq!(normalized(b"\x1b[38;05;256;1m"), "E[1m");
        assert_eq!(
            normalized(b"\x1b[38;5;58;5;1;58;5;7m"),
            "E[38;5;58;5;1;58:5:7m"
        );
        for seq in [
            &b"\x1b[38m"[..],
            b"\x1b[38;5m",
            b"\x1b[038;05;9;1m",
            // Values that would be codes: none is read as one.
            b"\x1b[38;5;48;1m",
            b"\x1b[38;5;58;5;3m",
            b"\x1b[48;2;58;5;9m",
            b"\x1b[38;2;1;38;4;7m",
            b"\x1b[38;2;1;2;58;5m",
        ] {
            assert_eq!(
                normalized(seq),
                String::from_utf8_lossy(seq).replace('\x1b', "E")
            );
        }
    }

    #[test]
    fn colon_colour_normalization_preserves_unrecognized_bytes() {
        assert_eq!(normalized(b"\x1b[38:2::10:20:30m"), "E[38;2;10;20;30m");
        assert_eq!(normalized(b"\x1b[38:5:196m"), "E[38;5;196m");
        assert_eq!(normalized(b"\x1b[1;38:2::4:5:6;3m"), "E[1;38;2;4;5;6;3m");
        // The colour-space id xterm skips, and the form in the next
        // parameter, which vt100 gave the whole SGR up at.
        assert_eq!(normalized(b"\x1b[38:2:1:10:20:30m"), "E[38;2;10;20;30m");
        assert_eq!(normalized(b"\x1b[38;5:9;1m"), "E[38;5;9;1m");
        assert_eq!(normalized(b"\x1b[48;2:1:2:3;1m"), "E[48;2;1;2;3;1m");
        assert_eq!(normalized(b"\x1b[48;2:7:1:2:3m"), "E[48;2;1;2;3m");
        assert_eq!(normalized(b"\x1b[38;5:256;1m"), "E[1m");
        // No colour xterm reads: one parameter, which vt100 skips.
        assert_eq!(normalized(b"\x1b[38;3:1;1m"), "E[38:3:1;1m");

        for seq in [
            &b"\x1b[4:3m"[..],
            &b"\x1b[38:2::9m"[..],
            &b"\x1b[38:3:1m"[..],
            &b"\x1b[?25l"[..],
            &b"\x1b]8;;http://x/\x1b\\"[..],
        ] {
            assert_eq!(
                normalized(seq),
                String::from_utf8_lossy(seq).replace('\x1b', "E"),
                "sequence {:?} must pass through untouched",
                String::from_utf8_lossy(seq)
            );
        }
    }

    /// A CSI of `len` bytes in all: `ESC [`, a run of `0`, then `tail`,
    /// whose last byte is the final one. The zeros pad the first parameter
    /// of `tail`, which keeps its value.
    fn padded_csi(len: usize, tail: &[u8]) -> Vec<u8> {
        let mut seq = b"\x1b[".to_vec();
        seq.resize(len - tail.len(), b'0');
        seq.extend_from_slice(tail);
        assert_eq!(seq.len(), len);
        seq
    }

    fn readable(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).replace('\x1b', "E")
    }

    #[test]
    fn a_csi_as_long_as_the_hold_bound_is_held_as_written() {
        let palette = padded_csi(CSI_HOLD_MAX, b"1;38:5:196m");
        let zeros = "0".repeat(CSI_HOLD_MAX - "E[1;38:5:196m".len());
        assert_eq!(normalized(&palette), format!("E[{zeros}1;38;5;196m"));
        let cup = padded_csi(CSI_HOLD_MAX, b"2;4H");
        assert_eq!(normalized(&cup), readable(&cup));
    }

    #[test]
    fn a_plain_csi_past_the_hold_bound_is_rewritten_from_vtes_values() {
        // One byte past the bound the parameters are held as vte holds
        // them (#730), and the rewrite works on that short form: the zeros
        // padding a value are gone and the value is what it was.
        let long = CSI_HOLD_MAX + 1;
        assert_eq!(normalized(&padded_csi(long, b"1;9m")), "E[1;9m");
        let palette = padded_csi(long, b"1;38:5:196m");
        assert_eq!(normalized(&palette), "E[1;38;5;196m");
        let truecolor = padded_csi(long, b";38:2::1:2:3m");
        assert_eq!(normalized(&truecolor), "E[0;38;2;1;2;3m");
        // Not an SGR: the same parameters, the same final byte.
        assert_eq!(normalized(&padded_csi(long, b"2;4H")), "E[2;4H");
        // A value saturates where vte's does.
        let huge = padded_csi(long, b"99999999;5m");
        assert_eq!(normalized(&huge), "E[65535;5m");
    }

    #[test]
    fn a_long_csi_keeps_only_the_32_values_vte_stores() {
        // vte stores 32 values and ignores every digit and separator after
        // them, so the blink and the reset written past those are nobody's.
        let mut seq = padded_csi(CSI_HOLD_MAX, b"9");
        seq.extend_from_slice(";1".repeat(31).as_bytes());
        seq.extend_from_slice(b";5;0:7;22m");
        let kept = format!("E[9{}m", ";1".repeat(31));
        assert_eq!(normalized(&seq), kept);
        // Split at the separator after the 32nd value, and one byte at a
        // time, it reads the same.
        let mut colors = ColorNormalizer::new();
        let mut out = Vec::new();
        for b in &seq {
            out.extend_from_slice(&colors.feed(std::slice::from_ref(b)));
        }
        assert_eq!(readable(&out), kept);
    }

    #[test]
    fn a_csi_past_the_hold_bound_that_is_not_plain_passes_through() {
        let long = CSI_HOLD_MAX + 40;
        // Shaped otherwise before the bound: every byte as it came.
        for seq in [
            [&b"\x1b[>"[..], &padded_csi(long, b"4m")[2..]].concat(),
            [&b"\x1b[ "[..], &padded_csi(long, b"4m")[2..]].concat(),
        ] {
            assert_eq!(normalized(&seq), readable(&seq));
        }
        // Shaped otherwise after it: what was read in the short form, then
        // the rest as it came. An intermediate makes it no SGR; CAN aborts
        // it, and its `m` is a letter; an ESC starts the next sequence,
        // which is held and rewritten as ever.
        for (tail, expected) in [
            (&b"4 m"[..], "E[4 m"),
            (b"4$m", "E[4$m"),
            (b"4\x18m", "E[4\x18m"),
            (b"4\x1b[38:5:9mX", "E[4E[38;5;9mX"),
        ] {
            assert_eq!(normalized(&padded_csi(long, tail)), expected, "{tail:?}");
        }
    }

    #[test]
    fn an_unterminated_csi_is_held_only_as_far_as_the_bound() {
        // A megabyte of parameter bytes and no final byte, in reads of one
        // byte, of seven, and of the reader's 8 KiB: no more than the bound
        // is held at any point (#730), and the split changes nothing. The
        // value saturates, as vte's does.
        let mut stream = b"\x1b[".to_vec();
        stream.resize(1 << 20, b'1');
        stream.extend_from_slice(b"mX\x1b[9mY");
        for read in [1, 7, 8192, stream.len()] {
            let mut colors = ColorNormalizer::new();
            let mut out = Vec::new();
            for chunk in stream.chunks(read) {
                out.extend_from_slice(&colors.feed(chunk));
                assert!(colors.pending.len() <= CSI_HOLD_MAX);
                assert!(colors.pending.capacity() <= 2 * CSI_HOLD_MAX);
            }
            assert_eq!(readable(&out), "E[65535mXE[9mY", "reads of {read}");
        }
    }

    #[test]
    fn a_control_inside_a_long_csi_leaves_it_held_and_read_as_vte_reads_it() {
        // A BEL inside the CSI is executed and the sequence goes on, held
        // in the short form and rewritten (#755); it used to pass through
        // to the parser from there. With 32 values stored vte ignores the
        // `0` after the BEL, so the 32nd value is still the italic `3`.
        // Appended to that value the `0` would make it `30`, a foreground
        // colour.
        let mut seq = padded_csi(CSI_HOLD_MAX, b"0");
        seq.extend_from_slice(";0".repeat(30).as_bytes());
        seq.extend_from_slice(b";3;\x070mX");
        let italic = |bytes: &[u8]| {
            let (rows, cols) = (super::super::vt100::nz(2), super::super::vt100::nz(10));
            let record = crate::emu::unhandled::Unhandled::default();
            let mut parser = crate::vt::Parser::new_with_callbacks(rows, cols, 0, record);
            parser.process(bytes);
            parser.screen().cell(0, 0).unwrap().italic()
        };
        assert!(italic(&seq));
        for split in [1, seq.len()] {
            let mut colors = ColorNormalizer::new();
            let mut out = Vec::new();
            for chunk in seq.chunks(split) {
                out.extend_from_slice(&colors.feed(chunk));
            }
            assert!(italic(&out), "{}", readable(&out));
            assert_eq!(readable(&out), format!("E[\u{7}{}3mX", "0;".repeat(31)));
        }
    }

    #[test]
    fn the_short_form_never_outgrows_the_bound() {
        // The longest short form: 32 values of five digits each, and
        // `u16::MAX` is the longest a value gets.
        let mut seq = b"\x1b[".to_vec();
        seq.extend_from_slice("000099999;".repeat(40).as_bytes());
        let mut colors = ColorNormalizer::new();
        let out = colors.feed(&seq);
        assert!(out.is_empty());
        assert_eq!(colors.pending.len(), 193);
        let mut out = colors.feed(b"m").into_owned();
        out.truncate(out.len() - 1);
        assert_eq!(readable(&out), format!("E[{}65535", "65535;".repeat(31)));
    }

    /// What is alike goes in and out as a whole (#1007), and comes to the
    /// same wherever a read ends.
    #[test]
    fn a_read_may_end_inside_a_run() {
        // Long enough to pass the bound while parameters are read.
        for zeros in [0, CSI_HOLD_MAX - 20, CSI_HOLD_MAX] {
            let zeros = "0".repeat(zeros);
            let stream = format!(
                "some text\x1b[{zeros}1;38;2;10;20;30mmore\x1b[{zeros}38:5:9;4m\u{6f22}\
                 \x1b[?{zeros}1049;25h\x1b[{zeros}3 mend\x1b[{zeros}58;5;1\x18;2mX"
            );
            let bytes = stream.as_bytes();
            let fed = |pieces: &[&[u8]]| {
                let mut colors = ColorNormalizer::new();
                let (mut out, mut written) = (Vec::new(), Vec::new());
                for piece in pieces {
                    let before = out.len();
                    out.extend_from_slice(&colors.feed(piece));
                    let shapes = colors.take_written().into_iter();
                    written.extend(shapes.map(|(at, shape)| (before + at, shape)));
                }
                (out, written)
            };
            let whole = fed(&[bytes]);
            assert_eq!(whole.1.len(), 1, "one that is rewritten");
            for at in 0..bytes.len() {
                assert_eq!(fed(&[&bytes[..at], &bytes[at..]]), whole, "cut at {at}");
            }
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(fed(&single), whole);
        }
        // Nothing is copied where there is nothing to hold.
        let mut colors = ColorNormalizer::new();
        assert!(matches!(colors.feed(b"text\r\n"), Cow::Borrowed(_)));
    }

    #[test]
    fn a_sequence_split_across_feeds_is_not_lost() {
        let mut colors = ColorNormalizer::new();
        assert_eq!(*colors.feed(b"a\x1b[38:5"), *b"a");
        assert_eq!(*colors.feed(b":9mX"), *b"\x1b[38;5;9mX");
    }

    #[test]
    fn an_aborted_csi_keeps_its_bytes() {
        // CAN inside a CSI: vte decides what it means.
        assert_eq!(normalized(b"\x1b[38:5:9\x18X"), "E[38:5:9\u{18}X");
        // A fresh sequence afterwards is still rewritten.
        assert_eq!(
            normalized(b"\x1b[31\x18\x1b[38:5:9mX"),
            "E[31\u{18}E[38;5;9mX"
        );
        // An ESC inside a CSI abandons it and starts over.
        assert_eq!(normalized(b"\x1b[31\x1b[38:5:9mX"), "E[31E[38;5;9mX");
    }

    /// A C0 control inside an escape is executed there and the escape goes
    /// on, in vte as in xterm; only CAN, SUB and ESC end it. The control goes
    /// out at once, behind the introducer, and the sequence is still held and
    /// rewritten (#755). DEL and the bytes from 0x80 are ignored there, and
    /// left out.
    #[test]
    fn a_control_inside_an_sgr_is_carried_out_and_the_sgr_still_rewritten() {
        assert_eq!(normalized(b"\x1b[3\x07mX"), "E[\u{7}3mX");
        assert_eq!(normalized(b"\x1b[1;\r\x089mX"), "E[\r\u{8}1;9mX");
        assert_eq!(normalized(b"\x1b\x07[5mX"), "E\u{7}[5mX");
        assert_eq!(normalized(b"\x1b[3\x7fmX"), "E[3mX");
        assert_eq!(normalized("\x1b[\u{e9}8mX".as_bytes()), "E[8mX");
        assert_eq!(normalized(b"\x1b[58;5;1\x07mX"), "E[\u{7}58:5:1mX");
        assert_eq!(normalized(b"\x1b[38:5:9\rmX"), "E[\r38;5;9mX");
        // Not an SGR: the same bytes, the control moved up behind the
        // introducer, which vte cannot tell apart.
        assert_eq!(normalized(b"\x1b[?25\rlX"), "E[\r?25lX");
        // CAN after one still aborts the sequence.
        assert_eq!(normalized(b"\x1b[3\x07\x18mX"), "E[\u{7}3\u{18}mX");
        // Held across feeds, with the control already out.
        let mut colors = ColorNormalizer::new();
        assert_eq!(*colors.feed(b"ab\x1b[38:5:9\r"), *b"ab\x1b[\r");
        assert_eq!(*colors.feed(b"mX"), *b"38;5;9mX");
    }
}
