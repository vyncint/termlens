//! A call that panics over its argument blames the line that made it, not a
//! line inside termlens (#999).
//!
//! One test in a binary of its own: it reads the location through the panic
//! hook, which the whole process shares.

use std::hint::black_box;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use termlens::{Key, Screen, Terminal};

mod common;
use common as util;

#[test]
fn a_panic_over_an_argument_names_the_callers_line() -> termlens::Result<()> {
    let mut t = Terminal::builder().spawn(util::fixture_bin("form-echo"))?;
    let s = Screen::parse("size: 10x2  cursor: 0,0\nhello\n")?;
    let (from, to) = black_box((5u16, 2u16));
    #[cfg(feature = "regex")]
    let re = regex::Regex::new("x").expect("a literal");

    let seen = Arc::new(Mutex::new(None));
    let hook_seen = Arc::clone(&seen);
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        *hook_seen.lock().unwrap() = info.location().map(|l| (l.file().to_owned(), l.line()));
    }));

    let mut wrong = Vec::new();
    // The call and `line!()` stay on one line, so the two agree.
    macro_rules! blames_this_line {
        ($call:expr) => {{
            let (line, call) = (line!(), stringify!($call));
            seen.lock().unwrap().take();
            let panicked = panic::catch_unwind(AssertUnwindSafe(|| drop($call))).is_err();
            let at = seen.lock().unwrap().take();
            if !panicked || at != Some((file!().to_owned(), line)) {
                wrong.push(format!("line {line}, `{call}`: {at:?}"));
            }
        }};
    }

    blames_this_line!(t.send(Key::F(13)));
    blames_this_line!(t.send(Key::Ctrl('é')));
    blames_this_line!(t.send_after(Duration::ZERO, Key::F(13)));
    blames_this_line!(t.send_after(Duration::ZERO, Key::Ctrl('é')));
    blames_this_line!(s.row_text(99));
    blames_this_line!(s.rect_text(from..to, ..));
    blames_this_line!(s.rect_text(.., from..to));
    blames_this_line!(s.mask_rect(from..to, ..));
    blames_this_line!(s.mask_rect(.., from..to));
    blames_this_line!(s.mask_matching("x", '漢'));
    // A needle with a newline takes the multi-row path.
    blames_this_line!(s.mask_matching("x\ny", '漢'));
    #[cfg(feature = "regex")]
    blames_this_line!(s.mask_matches(&re, '漢'));

    panic::set_hook(previous);
    assert!(
        wrong.is_empty(),
        "panics that did not name the call:\n{}",
        wrong.join("\n")
    );
    Ok(())
}
