//! The cells of a row, and the row of a snapshot that was made of them.
//! termlens's own, not upstream's.

use std::cell::OnceCell;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// The cells of one row of the grid, with what the last snapshot made of them.
///
/// The next snapshot shares that, as long as no cell has been written since
/// (#1006). A write that went unnoticed would show an old line in a new
/// screen, so it is not left to the functions that write: the cells are
/// private to this file, and the one way to change them is `deref_mut`, which
/// drops what was made of them.
#[derive(Clone, Debug)]
pub struct Cells {
    cells: Vec<super::Cell>,
    shown: OnceCell<Arc<crate::screen::Row>>,
}

impl Cells {
    pub fn new(cells: Vec<super::Cell>) -> Self {
        Self {
            cells,
            shown: OnceCell::new(),
        }
    }

    /// What was made of these cells, or what `make` makes of them now.
    pub fn shown(
        &self,
        make: impl FnOnce(&[super::Cell]) -> crate::screen::Row,
    ) -> &Arc<crate::screen::Row> {
        self.shown.get_or_init(|| Arc::new(make(&self.cells)))
    }

    /// What was made of these cells, if anything was since the last write.
    pub fn last_shown(&self) -> Option<&Arc<crate::screen::Row>> {
        self.shown.get()
    }
}

impl Deref for Cells {
    type Target = Vec<super::Cell>;

    fn deref(&self) -> &Self::Target {
        &self.cells
    }
}

impl DerefMut for Cells {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.shown.take();
        &mut self.cells
    }
}
