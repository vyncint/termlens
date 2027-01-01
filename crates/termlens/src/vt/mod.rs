//! The terminal's grid and the parser that draws on it: the crate `vt100`
//! 0.18.1 (MIT, by Jesse Luehrs), carried here as a private module. What was
//! changed since is listed in `README.md` beside this file.
//!
//! Bytes go into a [`Parser`], which keeps a [`Screen`]. What the screen does
//! not model is handed to the [`Callbacks`].

mod attrs;
mod callbacks;
mod cell;
mod cells;
mod grid;
mod parser;
mod perform;
mod row;
#[cfg(test)]
mod rules;
mod screen;
#[cfg(test)]
pub(crate) mod upstream;

pub use attrs::{Attrs, Color};
pub use callbacks::Callbacks;
pub use cell::Cell;
pub use parser::Parser;
pub use row::Row;
pub use screen::Screen;
