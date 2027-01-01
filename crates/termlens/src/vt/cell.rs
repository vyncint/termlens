use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

// chosen to make the size of the cell struct 32 bytes
const CONTENT_BYTES: usize = 22;

const IS_WIDE: u8 = 0b1000_0000;
const IS_WIDE_CONTINUATION: u8 = 0b0100_0000;
const LEN_BITS: u8 = 0b0001_1111;

/// Represents a single terminal cell.
#[derive(Clone, Copy, Debug, Eq)]
pub struct Cell {
    contents: [u8; CONTENT_BYTES],
    len: u8,
    attrs: super::attrs::Attrs,
}
const _: () = assert!(core::mem::size_of::<Cell>() == 32);

impl PartialEq<Self> for Cell {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        if self.attrs != other.attrs {
            return false;
        }
        let len = self.len();
        self.contents[..len] == other.contents[..len]
    }
}

impl Cell {
    pub(crate) const fn new() -> Self {
        Self {
            contents: [0; CONTENT_BYTES],
            len: 0,
            attrs: super::attrs::Attrs::new(),
        }
    }

    /// A cell with nothing on it, in the colors of `attrs` and without its
    /// attributes: what xterm clears a cell to, and what it brings one in as.
    pub(crate) fn blank(attrs: super::attrs::Attrs) -> Self {
        Self::bare(attrs.colors_only())
    }

    /// A cell with nothing on it, and all of `attrs`.
    pub(crate) fn bare(attrs: super::attrs::Attrs) -> Self {
        Self {
            attrs,
            ..Self::new()
        }
    }

    /// The second half of a wide character.
    pub(crate) fn second_half() -> Self {
        Self {
            len: IS_WIDE_CONTINUATION,
            ..Self::new()
        }
    }

    fn len(&self) -> usize {
        usize::from(self.len & LEN_BITS)
    }

    pub(crate) fn set(&mut self, c: char, a: super::attrs::Attrs) {
        self.len = 0;
        self.append_char(0, c);
        // if we're setting a single character, we can just look at that one
        // character to determine the cell width
        self.set_wide(c.width().unwrap_or(1) > 1);
        self.attrs = a;
    }

    /// The same for a character that is known to be one column wide.
    pub(crate) fn set_narrow(&mut self, c: char, a: super::attrs::Attrs) {
        if c.is_ascii() {
            self.contents[0] = c as u8;
            self.len = 1;
        } else {
            c.encode_utf8(&mut self.contents);
            self.len = c.len_utf8() as u8;
        }
        self.attrs = a;
    }

    pub(crate) fn append(&mut self, c: char) {
        let len = self.len();
        if len >= CONTENT_BYTES - 4 {
            return;
        }
        if len == 0 {
            self.contents[0] = b' ';
            self.len += 1;
        }

        // we already checked that we have space for another codepoint
        self.append_char(self.len(), c);
    }

    pub(crate) fn set_attrs(&mut self, a: super::attrs::Attrs) {
        self.attrs = a;
    }

    /// Takes the text away. The colors and attributes stay.
    pub(crate) fn clear_text(&mut self) {
        self.len = 0;
    }

    // Writes bytes representing c at start
    // Requires caller to verify start <= CODEPOINTS_IN_CELL * 4
    fn append_char(&mut self, start: usize, c: char) {
        c.encode_utf8(&mut self.contents[start..]);
        self.len += u8::try_from(c.len_utf8()).unwrap();
        // if we're appending characters, we have to account for emoji
        // presentation being requested, which can turn a base character that
        // is otherwise considered to be narrow into a wide character. A wide one
        // stays wide, also behind U+FE0E, which asks for the plain text of an
        // emoji: the cell after it is its second half.
        if c == '\u{FE0F}' && !self.is_wide() {
            self.set_wide(self.contents().width() > 1);
        }
    }

    /// Returns the text contents of the cell.
    ///
    /// Can include multiple unicode characters if combining characters are
    /// used, but will contain at most one character with a non-zero character
    /// width.
    // Since contents has been constructed by appending chars encoded as UTF-8 it will be valid UTF-8
    #[allow(clippy::missing_panics_doc)]
    #[must_use]
    pub fn contents(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap()
    }

    /// The same, as it is held.
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.contents[..self.len()]
    }

    /// Whether the cell is as [`new`](Self::new) makes it.
    pub(crate) fn is_blank(&self) -> bool {
        self.len == 0 && self.attrs.is_plain()
    }

    /// Returns whether the text data in the cell represents a wide character.
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.len & IS_WIDE != 0
    }

    /// Returns whether the cell contains the second half of a wide character
    /// (in other words, whether the previous cell in the row contains a wide
    /// character)
    #[must_use]
    pub fn is_wide_continuation(&self) -> bool {
        self.len & IS_WIDE_CONTINUATION != 0
    }

    fn set_wide(&mut self, wide: bool) {
        if wide {
            self.len |= IS_WIDE;
        } else {
            self.len &= !IS_WIDE;
        }
    }

    /// Returns the colors and the text attributes of the cell.
    #[cfg(test)]
    pub(crate) fn attrs(&self) -> &super::attrs::Attrs {
        &self.attrs
    }

    /// Returns the foreground color of the cell.
    #[must_use]
    pub fn fgcolor(&self) -> super::Color {
        self.attrs.fgcolor
    }

    /// Returns the background color of the cell.
    #[must_use]
    pub fn bgcolor(&self) -> super::Color {
        self.attrs.bgcolor
    }

    /// Returns whether the cell should be rendered with the bold text
    /// attribute.
    #[must_use]
    pub fn bold(&self) -> bool {
        self.attrs.bold()
    }

    /// Returns whether the cell should be rendered with the dim text
    /// attribute.
    #[must_use]
    pub fn dim(&self) -> bool {
        self.attrs.dim()
    }

    /// Returns whether the cell should be rendered with the italic text
    /// attribute.
    #[must_use]
    pub fn italic(&self) -> bool {
        self.attrs.italic()
    }

    /// Returns whether the cell should be rendered with the underlined text
    /// attribute.
    #[must_use]
    pub fn underline(&self) -> bool {
        self.attrs.underline()
    }

    /// Returns whether the cell should be rendered with the inverse text
    /// attribute.
    #[must_use]
    pub fn inverse(&self) -> bool {
        self.attrs.inverse()
    }

    /// Returns whether the cell should be rendered blinking.
    #[must_use]
    pub fn blink(&self) -> bool {
        self.attrs.blink()
    }

    /// Returns whether the cell should be rendered hidden.
    #[must_use]
    pub fn conceal(&self) -> bool {
        self.attrs.conceal()
    }

    /// Returns whether the cell should be rendered struck through.
    #[must_use]
    pub fn strikethrough(&self) -> bool {
        self.attrs.strikethrough()
    }
}
