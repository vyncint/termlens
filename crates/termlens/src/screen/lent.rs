//! The text of a cell, lent instead of copied where it is a character that
//! many cells hold.

/// The printable characters of ASCII, in order.
static ASCII: &str = text({
    const ALL: [u8; 0x7f - 0x20] = {
        let mut all = [0; 0x7f - 0x20];
        let mut n = 0;
        while n < all.len() {
            all[n] = 0x20 + n as u8;
            n += 1;
        }
        all
    };
    &ALL
});

/// The characters from U+2000 to U+2BFF, three bytes each: arrows, lines and
/// blocks, shapes, dingbats and braille, which programs draw frames, marks,
/// bars and spinners with.
static SIGNS: &str = text({
    const ALL: [u8; 3 * 0xc00] = {
        let mut all = [0; 3 * 0xc00];
        let mut n = 0;
        while n < 0xc00 {
            all[3 * n] = 0xe2;
            all[3 * n + 1] = 0x80 + (n >> 6) as u8;
            all[3 * n + 2] = 0x80 + (n & 0x3f) as u8;
            n += 1;
        }
        all
    };
    &ALL
});

const fn text(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => panic!("not UTF-8"),
    }
}

/// `text` with no copy of it, for a blank cell and one that holds a
/// character of [`ASCII`] or [`SIGNS`]. A snapshot had a small block of memory
/// for every cell that is not blank.
pub(crate) fn lent(text: &str) -> Option<&'static str> {
    match *text.as_bytes() {
        [] => Some(""),
        [byte @ 0x20..=0x7e] => {
            let at = usize::from(byte - 0x20);
            Some(&ASCII[at..=at])
        }
        [0xe2, high @ 0x80..=0xaf, low] => {
            let at = 3 * (usize::from(high - 0x80) * 64 + usize::from(low - 0x80));
            Some(&SIGNS[at..at + 3])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::lent;

    #[test]
    fn what_is_lent_is_the_same_text() {
        let mut count = 0;
        for ch in '\0'..='\u{ffff}' {
            let text = String::from(ch);
            if let Some(lent) = lent(&text) {
                assert_eq!(lent, text);
                count += 1;
            }
        }
        assert_eq!(count, 0x5f + 0xc00);
        assert_eq!(lent(""), Some(""));
        for two in ["ab", "a\u{301}", "\u{2500}\u{301}", "\u{2500}\u{2500}"] {
            assert_eq!(lent(two), None, "{two:?}");
        }
        for first_and_last in [" ", "~", "\u{2000}", "\u{2bff}"] {
            assert_eq!(lent(first_and_last), Some(first_and_last));
        }
    }
}
