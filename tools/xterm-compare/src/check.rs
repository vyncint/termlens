//! Looks at one stream in both terminals, and says why they differ.

use std::io;

use crate::generate::Size;
use crate::known::{self, Known};
use crate::picture::{Difference, Part, Picture};
use crate::shrink::{shorten, shrink};
use crate::stream::Stream;

/// A real xterm and termlens, or two stand-ins in a test.
pub(crate) trait Terminals {
    /// What both show after `stream`: xterm's picture first. `None` when
    /// termlens names something in the stream that it does not carry out,
    /// which it says by itself and nobody has to find.
    fn show(&mut self, stream: &Stream, size: Size) -> io::Result<Option<(Picture, Picture)>>;

    /// Starts over with an xterm that has shown nothing yet.
    fn renew(&mut self);
}

/// A difference that is on no list.
#[derive(Debug, Clone)]
pub(crate) struct Finding {
    /// As short as it gets.
    pub(crate) stream: Stream,
    pub(crate) size: Size,
    pub(crate) xterm: Picture,
    pub(crate) termlens: Picture,
    pub(crate) differences: Vec<Difference>,
}

/// A difference that the list knows.
#[derive(Debug, Clone)]
pub(crate) struct Explained {
    /// The entry that says why.
    pub(crate) entry: usize,
    /// What it was asked about.
    pub(crate) stream: Stream,
    pub(crate) differences: Vec<Difference>,
}

#[derive(Debug, Clone)]
pub(crate) enum Verdict {
    /// Both show the same.
    Same,
    /// termlens does not claim to carry it out.
    LeftOut,
    /// They differ, and the list says why.
    Known(Vec<Explained>),
    New(Box<Finding>),
    /// They differed, and do not in an xterm that has shown nothing else.
    /// What is in here is from the one that had.
    Unsteady(Box<Finding>),
}

fn differences(
    terminals: &mut impl Terminals,
    stream: &Stream,
    size: Size,
) -> io::Result<Option<Vec<Difference>>> {
    Ok(terminals
        .show(stream, size)?
        .map(|(xterm, termlens)| xterm.differences(&termlens)))
}

/// The part that is looked at first, of those that differ.
fn first(differences: &[Difference]) -> Option<Part> {
    differences.iter().map(|d| d.part).min()
}

/// What became of an entry of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Its stream shows the difference.
    True,
    /// It does not.
    Gone,
    /// termlens does not claim to carry its stream out, so nothing is compared.
    LeftOut,
}

/// Whether `entry` of the list is still true.
pub(crate) fn still_there(terminals: &mut impl Terminals, entry: &Known) -> io::Result<Entry> {
    Ok(match differences(terminals, &entry.stream, entry.size)? {
        None => Entry::LeftOut,
        Some(differences) if entry.is_shown_by(&differences) => Entry::True,
        Some(_) => Entry::Gone,
    })
}

/// Compares `stream`. If it differs, pieces are left out until only what
/// brings the difference about is there, and the list is asked for that. What
/// the list knows is then taken out of the stream, and the rest is compared
/// again: a known difference must not hide a new one.
///
/// So the list is asked before a number is made smaller, which is for whoever
/// reads the message. And a smaller one may not lead to a known difference,
/// which would hide the new one behind it.
///
/// What can be in any stream, by the list, is taken out at once. That finds
/// the same, and making a stream shorter takes many comparisons.
pub(crate) fn examine(
    terminals: &mut impl Terminals,
    known: &[Known],
    stream: &Stream,
    size: Size,
) -> io::Result<Verdict> {
    let mut causes: Vec<Explained> = Vec::new();
    let mut stream = stream.clone();
    loop {
        let Some(found) = differences(terminals, &stream, size)? else {
            return Ok(if causes.is_empty() {
                Verdict::LeftOut
            } else {
                Verdict::Known(causes)
            });
        };
        let Some(part) = first(&found) else {
            return Ok(if causes.is_empty() {
                Verdict::Same
            } else {
                Verdict::Known(causes)
            });
        };
        let mut all = known.iter();
        let at_once = all.position(|k| k.explains_all(&stream, size, &found));
        let cause = if let Some(entry) = at_once {
            Explained {
                entry,
                stream: stream.clone(),
                differences: found,
            }
        } else {
            let in_part = |all: &[Difference]| all.iter().any(|d| d.part == part);
            let shorter = shorten(&stream, size.cols, |shorter| {
                let all = differences(terminals, shorter, size)?;
                Ok::<_, io::Error>(all.is_some_and(|all| in_part(&all)))
            })?;
            let found = differences(terminals, &shorter, size)?.unwrap_or_default();
            let why =
                |stream: &Stream, all: &[Difference]| known::cause(known, stream, size, part, all);
            // One that differed only once has nothing more to say.
            let Some(entry) = why(&shorter, &found).filter(|_| in_part(&found)) else {
                let shortest = shrink(&shorter, size.cols, |smaller| {
                    let all = differences(terminals, smaller, size)?;
                    Ok::<_, io::Error>(
                        all.is_some_and(|all| in_part(&all) && why(smaller, &all).is_none()),
                    )
                })?;
                return confirmed(terminals, shortest, size, part);
            };
            Explained {
                entry,
                stream: shorter,
                differences: found,
            }
        };
        let rest = known[cause.entry].taken_out_of(&stream);
        if causes.iter().all(|c| c.entry != cause.entry) {
            causes.push(cause);
        }
        if rest == stream {
            return Ok(Verdict::Known(causes));
        }
        stream = rest;
    }
}

/// Looks once more, in an xterm that no other stream can have left anything
/// in.
fn confirmed(
    terminals: &mut impl Terminals,
    stream: Stream,
    size: Size,
    part: Part,
) -> io::Result<Verdict> {
    let look = |terminals: &mut _| -> io::Result<Option<Box<Finding>>> {
        let shown = Terminals::show(terminals, &stream, size)?;
        Ok(shown.map(|(xterm, termlens)| {
            Box::new(Finding {
                stream: stream.clone(),
                size,
                differences: xterm.differences(&termlens),
                xterm,
                termlens,
            })
        }))
    };
    let before = look(terminals)?;
    terminals.renew();
    let now = look(terminals)?;
    Ok(match (now, before) {
        (Some(now), _) if now.differences.iter().any(|d| d.part == part) => Verdict::New(now),
        (_, Some(before)) => Verdict::Unsteady(before),
        // It differed, so termlens did carry it out.
        (_, None) => Verdict::LeftOut,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::picture::{Cell, History, Look};

    const SIZE: Size = Size { cols: 4, rows: 2 };

    /// Two terminals that know letters, `CSI n m` and nothing else, where
    /// the second has the faults a test gives it.
    struct Pair {
        faults: fn(&Stream, &mut Picture),
        shown: u32,
        renewed: u32,
    }

    fn drawn(stream: &Stream) -> Picture {
        let mut text: String = stream
            .0
            .iter()
            .filter(|p| p.len() == 1 && p[0].is_ascii_lowercase())
            .map(|p| char::from(p[0]))
            .collect();
        text.truncate(4);
        let mut cells: Vec<Cell> = text
            .bytes()
            .map(|b| Cell {
                code: b.into(),
                look: Look::default(),
            })
            .collect();
        cells.resize(
            8,
            Cell {
                code: 0x20,
                look: Look::default(),
            },
        );
        Picture {
            cols: 4,
            rows: 2,
            cells,
            lines: vec![text, String::new()],
            wrapped: vec![false; 2],
            history: History::Unknown,
            cursor: (1, 1),
            reported: (1, 1),
            modes: BTreeMap::new(),
            shape: 2,
            title: String::new(),
            panicked: None,
        }
    }

    impl Terminals for Pair {
        fn show(&mut self, stream: &Stream, _: Size) -> io::Result<Option<(Picture, Picture)>> {
            self.shown += 1;
            if stream.0.iter().any(|p| p == b"\x1b[?7l") {
                return Ok(None);
            }
            let mut termlens = drawn(stream);
            (self.faults)(stream, &mut termlens);
            Ok(Some((drawn(stream), termlens)))
        }

        fn renew(&mut self) {
            self.renewed += 1;
        }
    }

    fn holds(stream: &Stream, piece: &[u8]) -> bool {
        stream.0.iter().any(|p| p == piece)
    }

    /// A reset leaves the cursor; a faint letter moves it too, and is bold.
    fn faults(stream: &Stream, picture: &mut Picture) {
        if holds(stream, b"\x1bc") {
            picture.cursor.0 = 2;
        }
        if holds(stream, b"\x1b[2m") && !picture.lines[0].is_empty() {
            picture.cells[0].look.set("bold", true);
        }
    }

    fn pair() -> Pair {
        Pair {
            faults,
            shown: 0,
            renewed: 0,
        }
    }

    fn known() -> Vec<Known> {
        crate::known::read(
            "[reset]\nsize: 4x2\nstream: \\033c\nparts: cursor\nneeds: \\033c\n\
             why: The cursor stays where it is.\n",
        )
        .unwrap()
    }

    fn examined(stream: &str) -> Verdict {
        examine(&mut pair(), &known(), &Stream::read(stream).unwrap(), SIZE).unwrap()
    }

    #[test]
    fn two_that_show_the_same_are_the_same() {
        assert!(matches!(examined(r"ab\033[1m"), Verdict::Same));
        assert!(matches!(examined(r"ab\033[?7l"), Verdict::LeftOut));
    }

    #[test]
    fn a_new_difference_is_found_and_made_short() {
        let Verdict::New(found) = examined(r"abc\033[1m\033[Hde\033[2m\033[K") else {
            panic!("no new difference");
        };
        assert_eq!(found.stream.quoted(), r"a\033[2m");
        assert_eq!(
            found.differences[0].says,
            "row 1, column 1 is plain in xterm, bold in termlens"
        );
    }

    #[test]
    fn a_known_difference_is_known_and_does_not_hide_a_new_one() {
        let Verdict::Known(causes) = examined(r"abc\033[1m\033cd") else {
            panic!("not the known difference");
        };
        assert_eq!(causes.len(), 1);
        assert_eq!(
            (causes[0].entry, causes[0].stream.bytes()),
            (0, b"\x1bc".to_vec())
        );
        let Verdict::New(found) = examined(r"abc\033[1m\033cd\033[2m") else {
            panic!("the known difference hid the new one");
        };
        assert_eq!(found.stream.quoted(), r"a\033[2m");
    }

    /// What can be in any stream needs no shorter one, and hides neither
    /// another difference nor another part of the picture.
    #[test]
    fn what_goes_with_anything_is_taken_out_at_once() {
        let list = |parts: &str| {
            crate::known::read(&format!(
                "[reset]\nsize: 4x2\nstream: \\033c\nparts: {parts}\nneeds: \\033c\n\
                 with: *\nwhy: The cursor stays where it is.\n",
            ))
            .unwrap()
        };
        let examined = |parts: &str, stream: &str| {
            let mut pair = pair();
            let stream = Stream::read(stream).unwrap();
            let verdict = examine(&mut pair, &list(parts), &stream, SIZE).unwrap();
            (verdict, pair.shown)
        };
        let (verdict, shown) = examined("cursor", r"abc\033[1m\033cd");
        assert!(matches!(verdict, Verdict::Known(causes) if causes[0].entry == 0));
        assert_eq!(shown, 2);
        let (verdict, _) = examined("cursor", r"abc\033[1m\033cd\033[2m");
        assert!(matches!(verdict, Verdict::New(found) if found.stream.quoted() == r"a\033[2m"));
        // The cursor is not what this entry speaks of.
        let (verdict, _) = examined("history", r"abc\033[1m\033cd");
        assert!(matches!(verdict, Verdict::New(found) if found.stream.quoted() == r"\033c"));
    }

    /// Here every SGR from 5 on makes a letter bold in termlens, and only
    /// that of `SGR 5` is known.
    #[test]
    fn a_smaller_number_does_not_make_a_new_difference_a_known_one() {
        let list = crate::known::read(
            "[five]\nsize: 4x2\nstream: \\033[5ma\nparts: look\nneeds: \\033[5m <letter>\n\
             why: What blinks is drawn as bold here.\n",
        )
        .unwrap();
        let mut pair = pair();
        pair.faults = |stream, picture| {
            let high = |p: &Vec<u8>| matches!(p.as_slice(), [0x1b, b'[', b'5'..=b'9', b'm']);
            if stream.0.iter().any(high) && !picture.lines[0].is_empty() {
                picture.cells[0].look.set("bold", true);
            }
        };
        let mut shortest = |stream: &str| {
            let stream = Stream::read(stream).unwrap();
            match examine(&mut pair, &list, &stream, SIZE).unwrap() {
                Verdict::New(found) => found.stream.quoted(),
                verdict => format!("{verdict:?}"),
            }
        };
        assert!(shortest(r"abc\033[5md").starts_with("Known"));
        assert_eq!(shortest(r"abc\033[8md"), r"\033[6ma");
    }

    #[test]
    fn an_entry_that_is_no_longer_true_is_seen() {
        let entry = &known()[0];
        let now = |pair: &mut Pair, entry| still_there(pair, entry).unwrap();
        assert_eq!(now(&mut pair(), entry), Entry::True);
        let mut fixed = pair();
        fixed.faults = |_, _| {};
        assert_eq!(now(&mut fixed, entry), Entry::Gone);
        // Another difference in the same stream is not this one.
        fixed.faults = |_, picture| picture.title = "x".to_owned();
        assert_eq!(now(&mut fixed, entry), Entry::Gone);
        // Nothing was compared for this one, so nobody may take it out for that.
        let not_carried_out = crate::known::read(
            "[no-wrap]\nsize: 4x2\nstream: a\\033[?7l\nparts: look\nneeds: \\033[?7l <letter>\n\
             why: termlens does not know it here.\n",
        )
        .unwrap();
        assert_eq!(now(&mut pair(), &not_carried_out[0]), Entry::LeftOut);
    }

    #[test]
    fn what_a_new_xterm_does_not_show_again_is_no_finding() {
        struct Leaks(Pair);
        impl Terminals for Leaks {
            fn show(&mut self, s: &Stream, z: Size) -> io::Result<Option<(Picture, Picture)>> {
                self.0.faults = if self.0.renewed == 0 {
                    faults
                } else {
                    |_, _| {}
                };
                self.0.show(s, z)
            }
            fn renew(&mut self) {
                self.0.renew();
            }
        }
        let stream = Stream::read(r"a\033[2m").unwrap();
        let verdict = examine(&mut Leaks(pair()), &known(), &stream, SIZE).unwrap();
        assert!(matches!(verdict, Verdict::Unsteady(..)), "{verdict:?}");
    }
}
