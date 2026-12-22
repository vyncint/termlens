//! History rows, shared between snapshots a chunk at a time (#856).
//!
//! A snapshot used to collect the retained history into a slice of its own,
//! one refcount per row, so every wait evaluation and every recorded frame
//! cost O(history) in time, and each recorded frame held its own copy of
//! the history index, 16 bytes a row. The emulator now keeps its history as
//! [`RowLog`]: sealed chunks of [`CHUNK`] rows that never change again, and
//! an open tail. A snapshot takes [`RowLog::shared`], which is built once
//! after the history changes and then handed out as one refcount, so
//! snapshots between two changes share all of it, and snapshots either side
//! of a change share every sealed chunk.

use std::cell::OnceCell;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

/// Rows a sealed chunk holds. Building a [`HistoryRows`] after a change
/// clones one pointer per chunk and the tail's rows, at most `CHUNK - 1`.
pub(crate) const CHUNK: usize = 256;

/// The retained history as a [`Screen`](crate::Screen) holds it: the rows,
/// oldest first, read through the chunks they live in. One pointer wide, so
/// it costs a `Screen` less than the slice it replaces.
pub(crate) struct HistoryRows<T>(Arc<Chunks<T>>);

struct Chunks<T> {
    /// Every chunk but the last holds exactly [`CHUNK`] rows.
    chunks: Box<[Arc<[T]>]>,
    /// Rows dropped off the front of the first chunk, fewer than [`CHUNK`].
    skip: usize,
    len: usize,
    /// [`RowLog::let_go`] when this was built.
    let_go: u64,
    /// [`RowLog::unkept`] when this was built.
    unkept: u64,
}

impl<T> HistoryRows<T> {
    pub(crate) fn len(&self) -> usize {
        self.0.len
    }

    /// How many rows have scrolled off and are not back on the screen: the
    /// ones here and, before them, the ones not kept (#955). No part of what
    /// a history is equal to or serialized as, which is its rows.
    pub(crate) fn scrolled_off(&self) -> u64 {
        self.0.unkept + self.0.len as u64
    }

    pub(crate) fn get(&self, row: usize) -> Option<&T> {
        if row >= self.0.len {
            return None;
        }
        let at = row + self.0.skip;
        self.0.chunks.get(at / CHUNK)?.get(at % CHUNK)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        self.0
            .chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .skip(self.0.skip)
            .take(self.0.len)
    }

    /// The rows this keeps in memory that the log had let go of by the time
    /// it built `later`, which so holds none of them. They are the first
    /// ones here, those already dropped off the front of the first chunk
    /// included, since rows leave at the front. The ones a taller screen
    /// pulled back left at the other end, and as many of the first stand in
    /// for them here: right for counting what this holds beyond `later`.
    pub(crate) fn let_go_by(&self, later: &Self) -> impl Iterator<Item = &T> + '_ {
        let let_go = later.0.let_go.saturating_sub(self.0.let_go);
        self.0
            .chunks
            .iter()
            .flat_map(|chunk| chunk.iter())
            .take(usize::try_from(let_go).unwrap_or(usize::MAX))
    }

    /// Whether `self` and `other` are the one history, not merely equal.
    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether the two hold their first sealed chunk in one allocation.
    #[cfg(test)]
    pub(crate) fn shares_first_chunk(&self, other: &Self) -> bool {
        match (self.0.chunks.first(), other.0.chunks.first()) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl<T> Clone for HistoryRows<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for HistoryRows<T> {
    fn default() -> Self {
        Self(Arc::new(Chunks {
            chunks: Box::new([]),
            skip: 0,
            len: 0,
            let_go: 0,
            unkept: 0,
        }))
    }
}

impl<T> FromIterator<T> for HistoryRows<T> {
    fn from_iter<I: IntoIterator<Item = T>>(rows: I) -> Self {
        let mut log = RowLog::default();
        for row in rows {
            log.push_back(row);
        }
        log.seal()
    }
}

impl<T> From<Vec<T>> for HistoryRows<T> {
    fn from(rows: Vec<T>) -> Self {
        rows.into_iter().collect()
    }
}

/// A row by index, panicking past the end as a slice does.
impl<T> std::ops::Index<usize> for HistoryRows<T> {
    type Output = T;

    fn index(&self, row: usize) -> &T {
        self.get(row)
            .unwrap_or_else(|| panic!("history row {row} past the end of {}", self.len()))
    }
}

impl<T: PartialEq> PartialEq for HistoryRows<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: Eq> Eq for HistoryRows<T> {}

/// A list, as the slice it replaces printed.
impl<T: fmt::Debug> fmt::Debug for HistoryRows<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// A sequence of rows, as the slice it replaces serialized.
#[cfg(feature = "serde")]
impl<T: serde::Serialize> serde::Serialize for HistoryRows<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

/// The emulator's history: sealed chunks, an open tail, and the
/// [`HistoryRows`] last built from them, kept until they change.
pub(crate) struct RowLog<T> {
    sealed: VecDeque<Arc<[T]>>,
    tail: Vec<T>,
    /// Rows dropped off the front of `sealed[0]`; 0 while `sealed` is
    /// empty.
    skip: usize,
    /// How many rows this has let go of, of all it was given. A row dropped
    /// off the front of a sealed chunk is kept with it until all are.
    let_go: u64,
    /// How many rows scrolled off before the oldest one here: dropped off
    /// the front, or never given to this ([`pass_over`](Self::pass_over)).
    unkept: u64,
    /// What [`shared`](Self::shared) hands out until the next change. A
    /// `OnceCell` because a snapshot reads the emulator through `&self`;
    /// the emulator is `Send` and never shared, so nothing here needs a
    /// lock.
    shared: OnceCell<HistoryRows<T>>,
}

impl<T> Default for RowLog<T> {
    fn default() -> Self {
        Self {
            sealed: VecDeque::new(),
            tail: Vec::new(),
            skip: 0,
            let_go: 0,
            unkept: 0,
            shared: OnceCell::new(),
        }
    }
}

impl<T> RowLog<T> {
    pub(crate) fn len(&self) -> usize {
        self.sealed.len() * CHUNK - self.skip + self.tail.len()
    }

    /// Append the newest row.
    pub(crate) fn push_back(&mut self, row: T) {
        self.shared.take();
        self.tail.push(row);
        if self.tail.len() == CHUNK {
            self.sealed.push_back(std::mem::take(&mut self.tail).into());
        }
    }

    /// Count `rows` that scrolled off and were gone before this could be
    /// given them, all of them older than any row it is given next.
    pub(crate) fn pass_over(&mut self, rows: usize) {
        if rows > 0 {
            self.shared.take();
            self.unkept += rows as u64;
        }
    }

    /// Drop the oldest row, as a history at its bound does.
    pub(crate) fn pop_front(&mut self) {
        self.shared.take();
        if self.sealed.is_empty() {
            if !self.tail.is_empty() {
                self.tail.remove(0);
                self.let_go += 1;
                self.unkept += 1;
            }
            return;
        }
        self.unkept += 1;
        self.skip += 1;
        if self.skip == CHUNK {
            self.sealed.pop_front();
            self.skip = 0;
            self.let_go += CHUNK as u64;
        }
    }

    /// The everything-built [`HistoryRows`], with the tail sealed too. For
    /// [`FromIterator`], which never appends again.
    fn seal(mut self) -> HistoryRows<T> {
        let tail = std::mem::take(&mut self.tail);
        let len = self.len() + tail.len();
        let mut chunks: Vec<Arc<[T]>> = self.sealed.into();
        chunks.push(tail.into());
        HistoryRows(Arc::new(Chunks {
            chunks: chunks.into(),
            skip: self.skip,
            len,
            let_go: self.let_go,
            unkept: self.unkept,
        }))
    }
}

impl<T: Clone> RowLog<T> {
    /// Drop the newest row, as rows a taller screen pulls back out of
    /// history do. A sealed chunk is opened again to do it, which a resize
    /// does at most once for each chunk it reaches.
    pub(crate) fn pop_back(&mut self) {
        self.shared.take();
        if self.tail.is_empty() {
            let Some(last) = self.sealed.pop_back() else {
                return;
            };
            let from = if self.sealed.is_empty() {
                std::mem::take(&mut self.skip)
            } else {
                0
            };
            self.tail = last[from..].to_vec();
            self.let_go += from as u64;
        }
        self.tail.pop();
        self.let_go += 1;
    }

    /// The history as a snapshot holds it: built after a change, one
    /// pointer per sealed chunk and a copy of the tail, and the same
    /// [`HistoryRows`] after that until the next change.
    pub(crate) fn shared(&self) -> HistoryRows<T> {
        self.shared
            .get_or_init(|| {
                let chunks: Box<[Arc<[T]>]> = self
                    .sealed
                    .iter()
                    .cloned()
                    .chain(std::iter::once(Arc::from(self.tail.as_slice())))
                    .collect();
                HistoryRows(Arc::new(Chunks {
                    chunks,
                    skip: self.skip,
                    len: self.len(),
                    let_go: self.let_go,
                    unkept: self.unkept,
                }))
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log against a `VecDeque` doing the same thing, through every
    /// chunk boundary: pushes, evictions from the front at a bound, and
    /// rows pulled back off the end, read through `shared` after each step.
    /// With them the count of what scrolled off, in which a row that is no
    /// longer kept stays and one pulled back does not (#955).
    #[test]
    fn a_row_log_reads_as_the_rows_it_was_given() {
        let mut log = RowLog::default();
        let mut model = VecDeque::new();
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % bound
        };
        let mut row = 0u32;
        let mut scrolled_off = 0;
        for _ in 0..20_000 {
            match next(11) {
                0 => {
                    log.pop_back();
                    scrolled_off -= u64::from(model.pop_back().is_some());
                }
                1 | 2 => {
                    log.pop_front();
                    model.pop_front();
                }
                3 => {
                    let rows = next(3);
                    log.pass_over(usize::try_from(rows).unwrap());
                    scrolled_off += rows;
                }
                _ => {
                    scrolled_off += 1;
                    row += 1;
                    log.push_back(row);
                    model.push_back(row);
                    // A bound, as the emulator keeps one.
                    while model.len() > 700 {
                        log.pop_front();
                        model.pop_front();
                    }
                }
            }
            let shared = log.shared();
            assert_eq!(shared.scrolled_off(), scrolled_off);
            assert_eq!(log.len(), model.len());
            assert_eq!(shared.len(), model.len());
            assert!(shared.iter().eq(model.iter()));
            let probe = usize::try_from(next(model.len() as u64 + 2)).unwrap();
            assert_eq!(shared.get(probe), model.get(probe));
        }
    }

    /// Two snapshots with no change between them are one history; either
    /// side of a change they share every sealed chunk (#856).
    #[test]
    fn snapshots_share_the_history_they_have_in_common() {
        let mut log: RowLog<Arc<str>> = RowLog::default();
        for row in 0..1000 {
            log.push_back(Arc::from(format!("row {row}")));
        }
        let (a, b) = (log.shared(), log.shared());
        assert!(a.ptr_eq(&b));
        log.push_back(Arc::from("one more"));
        let c = log.shared();
        assert!(!a.ptr_eq(&c));
        assert!(a.shares_first_chunk(&c));
        assert_eq!(c.len(), 1001);
        assert_eq!(c.get(1000).map(|row| &**row), Some("one more"));
    }

    /// What a history keeps that a later one does not, against the rows
    /// each has in its chunks, by their addresses: through every chunk
    /// boundary, and with more rows in between than the log holds (#922).
    #[test]
    fn a_history_knows_the_rows_only_it_keeps() {
        fn kept(history: &HistoryRows<Arc<u32>>) -> Vec<*const u32> {
            let chunks = history.0.chunks.iter();
            chunks
                .flat_map(|chunk| chunk.iter().map(Arc::as_ptr))
                .collect()
        }
        for bound in [1, 10, 255, 256, 257, 1000] {
            let mut log = RowLog::default();
            let mut row = 0;
            // Kept to the end, so that no address is used twice.
            let mut histories: Vec<HistoryRows<Arc<u32>>> = Vec::new();
            for scrolled in [0, 1, 3, 255, 0, 256, 257, 700, 5, 2000, 1, 40, 300] {
                for _ in 0..scrolled {
                    row += 1;
                    log.push_back(Arc::new(row));
                    if log.len() > bound {
                        log.pop_front();
                    }
                }
                let now = log.shared();
                for before in &histories {
                    let now = kept(&now);
                    let mut only = kept(before);
                    only.retain(|row| !now.contains(row));
                    let let_go: Vec<_> = before.let_go_by(&log.shared()).map(Arc::as_ptr).collect();
                    assert_eq!(let_go, only, "bound {bound}, {scrolled} rows on");
                }
                histories.push(now);
            }
        }
        // A resize takes rows back off the end, and others follow them: as
        // many are said to be gone from the front. The chunk it opens again
        // lets go of the 44 rows it had dropped off its front.
        let mut log = RowLog::default();
        for row in 0..600 {
            log.push_back(Arc::new(row));
        }
        for _ in 0..300 {
            log.pop_front();
        }
        let before = log.shared();
        for _ in 0..100 {
            log.pop_back();
        }
        for row in 0..30 {
            log.push_back(Arc::new(row));
        }
        let now = kept(&log.shared());
        let mut only = kept(&before);
        only.retain(|row| !now.contains(row));
        assert_eq!(only.len(), 144);
        assert_eq!(before.let_go_by(&log.shared()).count(), 144);
    }

    #[test]
    fn collected_rows_read_back_in_order() {
        let rows: HistoryRows<usize> = (0..CHUNK * 2 + 3).collect();
        assert_eq!(rows.len(), CHUNK * 2 + 3);
        assert!(rows.iter().copied().eq(0..CHUNK * 2 + 3));
        assert_eq!(rows.get(CHUNK * 2 + 2), Some(&(CHUNK * 2 + 2)));
        assert_eq!(rows.get(CHUNK * 2 + 3), None);
        let empty: HistoryRows<usize> = std::iter::empty().collect();
        assert_eq!(empty, HistoryRows::default());
        assert_eq!(
            format!("{rows:?}").len(),
            format!("{:?}", rows.iter().collect::<Vec<_>>()).len()
        );
    }
}
