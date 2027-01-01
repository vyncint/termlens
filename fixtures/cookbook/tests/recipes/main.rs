//! The recipes of `docs/COOKBOOK.md` as files. Each one is a whole test file
//! that a reader can copy, so nothing in them is special to this repository.
//! The page shows them word for word, and `tests/page.rs` compares the two.

// Windows' own console does not pass on that the program asks for the mouse.
#[cfg(not(all(windows, not(newer_conpty))))]
mod click;
mod clock;
mod end;
mod form;
mod highlight;
mod keys;
mod password;
mod prints;
mod sizes;
