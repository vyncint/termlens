//! Inline graphics: the payloads an application transmitted, and — with the
//! `decode` feature — what they depicted.
//!
//! Two protocols reach a terminal as escape strings rather than as cells:
//! kitty's (`APC G <control> ; <base64> ST`) and sixel's
//! (`DCS <params> q <data> ST`). Neither touches the grid, so no content
//! predicate can see one, and until a payload is *captured* the only
//! questions a test can ask are "did anything go out?" and "how big was it?".
//!
//! Capturing is not rendering. termlens draws no pixels and goes on declining
//! both protocols in DA1 unless a test declares otherwise with
//! [`TerminalBuilder::graphics`](crate::TerminalBuilder::graphics) — which is
//! precisely why an application that transmits one anyway is worth catching.
//! What capture adds is the other half of the assertion: *which* image, of
//! what size, placed where, and — decoded — of what colour.
//!
//! This is the same position [`Clipboard`](crate::Clipboard) takes on
//! `OSC 52`. A write is not a question, the application's own toast proves
//! only that the code path ran, and the payload is usually the behaviour
//! actually under test.
//!
//! ```no_run
//! # fn main() -> termlens::Result<()> {
//! # let mut t = termlens::Terminal::builder().spawn("true")?;
//! let screen = t.wait_frame(|s| s.contains("ready"))?;
//! let seen = screen.graphics();
//! let image = seen.payloads().last().expect("the chart went out as an image");
//! // Placed on exactly the character cells the layout reserved.
//! assert_eq!(image.cells(), Some((106, 7)));
//! # Ok(())
//! # }
//! ```

use std::fmt;
use std::sync::Arc;

/// How many payload bytes are kept for inspection by default: enough for a
/// screenful of chart at any plausible cell size, and small enough that a
/// suite which never looks at an image pays nothing it would notice.
///
/// [`TerminalBuilder::capture_graphics`](crate::TerminalBuilder::capture_graphics)
/// moves it, in either direction.
pub(crate) const DEFAULT_CAPTURE: usize = 4 << 20;

/// The most payloads retained at once, however small they are. A sliding
/// window like scrollback's: an application that redraws for an hour must
/// not grow this without limit, and it is the recent ones an assertion is
/// about.
pub(crate) const HISTORY: usize = 512;

/// Which protocol carried a payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum GraphicsProtocol {
    /// The kitty graphics protocol: `APC G <control> ; <base64> ST`.
    Kitty,
    /// Sixel: `DCS <params> q <data> ST`.
    Sixel,
}

impl fmt::Display for GraphicsProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GraphicsProtocol::Kitty => "kitty",
            GraphicsProtocol::Sixel => "sixel",
        })
    }
}

/// What the application asked the terminal to *do* with an image.
///
/// Only kitty distinguishes these; a sixel is always drawn where the cursor
/// stands, so it reports [`TransmitAndPlace`](Self::TransmitAndPlace).
///
/// The distinction is not cosmetic: a delete carries no picture, and counting
/// one as an image transmitted makes "how many images did this frame send?"
/// answer with the number of *escapes* instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum GraphicsAction {
    /// `a=t`: transmit the data, place it later. A transmission that names
    /// no action is this one, the protocol's default.
    Transmit,
    /// `a=p`: place an image transmitted earlier.
    Place,
    /// `a=T`, and every sixel: transmit and place in one go.
    TransmitAndPlace,
    /// `a=d`: delete an image, or the placements made from one.
    Delete,
    /// `a=f` (transmit a frame), `a=a` (animate), `a=c` (compose) and
    /// anything else the protocol grows. Named rather than folded into
    /// [`Transmit`](Self::Transmit): guessing that an unknown action carries
    /// a picture is how a count starts lying.
    Other,
}

impl GraphicsAction {
    /// Whether this action carries image data — the question
    /// [`GraphicsSeen::total`] is counting.
    #[must_use]
    pub fn carries_image(self) -> bool {
        matches!(
            self,
            GraphicsAction::Transmit | GraphicsAction::TransmitAndPlace
        )
    }
}

/// How the pixels in a payload are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum GraphicsFormat {
    /// kitty `f=24`: three bytes a pixel.
    Rgb,
    /// kitty `f=32`: four bytes a pixel.
    Rgba,
    /// kitty `f=100`: a PNG file. Decoding one is out of scope — termlens
    /// carries no image codec — so `GraphicsPayload::decode` reports it
    /// as unsupported rather than guessing.
    Png,
    /// The sixel data stream itself.
    Sixel,
    /// A kitty `f=` value this crate does not know.
    Other(u32),
}

impl fmt::Display for GraphicsFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GraphicsFormat::Rgb => f.write_str("rgb"),
            GraphicsFormat::Rgba => f.write_str("rgba"),
            GraphicsFormat::Png => f.write_str("png"),
            GraphicsFormat::Sixel => f.write_str("sixel"),
            GraphicsFormat::Other(value) => write!(f, "f={value}"),
        }
    }
}

/// Where a kitty transmission says its bytes are (`t=`).
///
/// Only [`Direct`](Self::Direct) carries the image in the escape itself.
/// The rest name something outside the stream — a path, or a shared-memory
/// object — so the payload body is a *name*, not pixels, and
/// `GraphicsPayload::decode` refuses it rather than decoding the name
/// (#402). termlens never opens the path or the mapping: what an
/// application under test points at is not something a harness should read.
///
/// Its JSON is the variant's name, `"File"`, where the other graphics enums
/// write `snake_case`: 0.11.2 to 0.11.16 refuse a whole saved screen over
/// any other spelling. Both are read (#984).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum GraphicsTransmission {
    /// kitty `t=d`, and the default when a transmission names no medium:
    /// the bytes are in the escape.
    #[cfg_attr(feature = "serde", serde(alias = "direct"))]
    Direct,
    /// kitty `t=f`: the body is the path of a file to read.
    #[cfg_attr(feature = "serde", serde(alias = "file"))]
    File,
    /// kitty `t=t`: the body is the path of a temporary file, to be
    /// deleted after reading.
    #[cfg_attr(feature = "serde", serde(alias = "temp_file"))]
    TempFile,
    /// kitty `t=s`: the body is the name of a POSIX shared-memory object.
    #[cfg_attr(feature = "serde", serde(alias = "shared_memory"))]
    SharedMemory,
    /// A kitty `t=` value this crate does not know. Decoding refuses it:
    /// an unknown medium is exactly as likely to be indirect as not, and
    /// guessing is how the body of one got decoded as pixels to begin with.
    #[cfg_attr(feature = "serde", serde(alias = "other"))]
    Other(u8),
}

impl GraphicsTransmission {
    /// The byte the application wrote.
    #[must_use]
    fn code(self) -> u8 {
        match self {
            GraphicsTransmission::Direct => b'd',
            GraphicsTransmission::File => b'f',
            GraphicsTransmission::TempFile => b't',
            GraphicsTransmission::SharedMemory => b's',
            GraphicsTransmission::Other(value) => value,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            b'd' => GraphicsTransmission::Direct,
            b'f' => GraphicsTransmission::File,
            b't' => GraphicsTransmission::TempFile,
            b's' => GraphicsTransmission::SharedMemory,
            other => GraphicsTransmission::Other(other),
        }
    }
}

impl fmt::Display for GraphicsTransmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "t={}", char::from(self.code()))
    }
}

/// One inline image an application transmitted, as observed on the wire.
///
/// Read the list from [`GraphicsSeen::payloads`]. Every field is a fact the
/// application stated or the wire carried — nothing here is inferred from a
/// rendering, because there is no rendering.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub struct GraphicsPayload {
    protocol: GraphicsProtocol,
    action: GraphicsAction,
    format: GraphicsFormat,
    compressed: bool,
    transmission: Option<GraphicsTransmission>,
    id: Option<u32>,
    size: Option<(u32, u32)>,
    cells: Option<(u16, u16)>,
    chunks: u32,
    bytes: u64,
    at: (u16, u16),
    data: Option<Arc<[u8]>>,
    /// sixel's background select, the second parameter of its DCS header
    /// (`P2`), 0 where the header leaves it out; always 0 for kitty. 1 has
    /// a decode leave what no sixel painted transparent, and anything else
    /// has it fill the declared raster area with colour register 0 first,
    /// as xterm and Windows Terminal draw it (#766). `data` starts after the
    /// header, and this is the one fact of the header a decode needs.
    ///
    /// In the JSON only where it is not 0: a payload with the default header
    /// writes the document earlier releases wrote, one they wrote — which
    /// never recorded it — reads as 0, and their reader, a derive that skips
    /// a key it does not know, reads one that has it. Everywhere else it is
    /// always written: see the `Serialize` impl.
    #[cfg_attr(feature = "serde", serde(default))]
    background_select: u32,
}

/// The derive's shape, field for field, but for the background select:
/// left out at 0 only by a human-readable serializer, the JSON's, and
/// written everywhere else. A format without field names, postcard or
/// bincode, reads a struct's fields by position, and the derive's
/// `skip_serializing_if` left that one out of the sequence, so a `Screen`
/// holding any payload no longer read back from its own bytes there,
/// where 0.11.10's did.
#[cfg(feature = "serde")]
impl serde::Serialize for GraphicsPayload {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let skip = serializer.is_human_readable() && self.background_select == 0;
        let mut payload =
            serializer.serialize_struct("GraphicsPayload", if skip { 12 } else { 13 })?;
        payload.serialize_field("protocol", &self.protocol)?;
        payload.serialize_field("action", &self.action)?;
        payload.serialize_field("format", &self.format)?;
        payload.serialize_field("compressed", &self.compressed)?;
        payload.serialize_field("transmission", &self.transmission)?;
        payload.serialize_field("id", &self.id)?;
        payload.serialize_field("size", &self.size)?;
        payload.serialize_field("cells", &self.cells)?;
        payload.serialize_field("chunks", &self.chunks)?;
        payload.serialize_field("bytes", &self.bytes)?;
        payload.serialize_field("at", &self.at)?;
        payload.serialize_field("data", &self.data)?;
        if skip {
            payload.skip_field("background_select")?;
        } else {
            payload.serialize_field("background_select", &self.background_select)?;
        }
        payload.end()
    }
}

impl fmt::Debug for GraphicsPayload {
    /// Compact on purpose: a `Screen` is embedded in every error, and a
    /// derived `Debug` would put a megabyte of base64 into a CI log —
    /// which is how a failure ends up with no diagnosable output at all.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:?} {}",
            self.protocol,
            self.action,
            match self.size {
                Some((w, h)) => format!("{w}x{h}px"),
                None => "?px".into(),
            }
        )?;
        if let Some((cols, rows)) = self.cells {
            let [cols, rows] = [cols, rows].map(|side| match side {
                0 => "?".to_owned(),
                _ => side.to_string(),
            });
            write!(f, " {cols}x{rows}cells")?;
        }
        write!(f, " at {:?}", self.at)?;
        if let Some(transmission) = self.transmission {
            write!(f, " {transmission}")?;
        }
        if let Some(id) = self.id {
            write!(f, " i={id}")?;
        }
        write!(f, " {} {} bytes", self.format, self.bytes)?;
        if self.compressed {
            f.write_str(" zlib")?;
        }
        if self.chunks > 1 {
            write!(f, " in {} chunks", self.chunks)?;
        }
        if self.data.is_none() {
            f.write_str(" (not captured)")?;
        }
        Ok(())
    }
}

impl GraphicsPayload {
    /// Which protocol carried it.
    #[must_use]
    pub fn protocol(&self) -> GraphicsProtocol {
        self.protocol
    }

    /// What the application asked the terminal to do with it.
    #[must_use]
    pub fn action(&self) -> GraphicsAction {
        self.action
    }

    /// How the pixels are encoded.
    #[must_use]
    pub fn format(&self) -> GraphicsFormat {
        self.format
    }

    /// Whether the data is zlib-compressed (kitty `o=z`).
    #[must_use]
    pub fn compressed(&self) -> bool {
        self.compressed
    }

    /// Where the application said this transmission's bytes are (kitty
    /// `t=`), or `None` when it named no medium — which kitty defines as
    /// [`Direct`](GraphicsTransmission::Direct).
    #[must_use]
    pub fn transmission(&self) -> Option<GraphicsTransmission> {
        self.transmission
    }

    /// The image id the application gave it (kitty `i=`), if any.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.id
    }

    /// The image's size in pixels, as the application *declared* it — kitty
    /// `s=`/`v=`, or a sixel's raster attributes, as xterm reads them: a side
    /// that is 0 or left empty is 1, and of several the larger of each side
    /// counts, wherever in the data they stand.
    ///
    /// `None` when nothing declared both sides, which for sixel means the
    /// size is implicit in the data; `GraphicsPayload::decode` computes it
    /// there.
    /// A sixel that paints past its declared size decodes to everything it
    /// painted, as xterm draws it, while this stays what was declared.
    #[must_use]
    pub fn size(&self) -> Option<(u32, u32)> {
        self.size
    }

    /// The placement the application pinned, in character cells (kitty
    /// `c=`/`r=`), as `(cols, rows)`.
    ///
    /// A side is 0 when the application gave the other one alone: it leaves
    /// that side to the terminal, which keeps the proportions of the image.
    /// `None` when it gave neither, and for an escape about the frames of an
    /// animation, where `c=` and `r=` are the numbers of two frames.
    ///
    /// This is the field that keeps an image in step with the text around it:
    /// an application that lays out a grid in cells and then transmits an
    /// image of the wrong cell extent draws a picture that slides out from
    /// under its own labels, and nothing on screen says so.
    #[must_use]
    pub fn cells(&self) -> Option<(u16, u16)> {
        self.cells
    }

    /// Where the cursor stood when the payload completed, as `(row, col)` —
    /// which for both protocols is the image's top-left corner. A terminal
    /// that speaks the protocol moves the cursor past the image afterwards,
    /// and so does a termlens terminal declared to
    /// ([`graphics`](crate::TerminalBuilder::graphics)); text that scrolls
    /// later leaves this where the image was placed.
    #[must_use]
    pub fn at(&self) -> (u16, u16) {
        self.at
    }

    /// Escapes the transmission was split across. Kitty caps a payload at
    /// 4096 bytes and continues with `m=1`, so any image of consequence
    /// arrives in several; they are one payload here.
    #[must_use]
    pub fn chunks(&self) -> u32 {
        self.chunks
    }

    /// Bytes this payload occupied on the wire, summed over its chunks:
    /// everything between introducer and terminator, control blocks
    /// included, since that is what the application actually spent.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The image data as it arrived: the base64 body for kitty with the
    /// control blocks stripped and the chunks joined, and everything after
    /// the `q` that closes the header for sixel.
    ///
    /// `None` when the payload fell past the capture bound — see
    /// [`TerminalBuilder::capture_graphics`](crate::TerminalBuilder::capture_graphics).
    /// Deliberately distinct from `Some(&[])`, which is a real transmission
    /// of nothing.
    #[must_use]
    pub fn data(&self) -> Option<&[u8]> {
        self.data.as_deref()
    }

    /// Decode the payload into pixels.
    ///
    /// Supports kitty `f=24`/`f=32`, zlib-compressed or not, and the sixel
    /// data stream. Everything else — `f=100` (PNG), an action that carries
    /// no image, a payload past the capture bound — is an [error naming the
    /// reason](DecodeError) rather than a `None` a test could mistake for
    /// "the image was empty".
    ///
    /// Decoding is done here, on demand, and never as the bytes arrive: a
    /// test that only counts payloads should not pay for inflating them.
    ///
    /// A sixel decodes in the colours its registers hold where its data
    /// ends, as xterm draws it: a register redefined after painting
    /// recolours every pixel painted with it, and the background filled
    /// from register 0 (see [`Bitmap::pixel`]).
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::NotCaptured`] when the payload exceeded the
    /// capture bound, [`DecodeError::NoImage`] when the action carries no
    /// image, and [`DecodeError::Unsupported`] when its format is not
    /// supported. [`DecodeError::Malformed`] covers contradictory or invalid
    /// payload data, including data that cannot be decoded within its declared
    /// size, and the kitty pixel data kitty refuses too: data short of the
    /// declared size, zlib data more than 1024 bytes past it or that does
    /// not inflate to exactly that size, and raw data more than 10 bytes
    /// past it. Raw data within those 10 bytes decodes from its declared
    /// prefix, as kitty draws it.
    /// [`DecodeError::TooLarge`] covers declared dimensions or sixel commands
    /// beyond the 4096-pixel and related safety limits.
    #[cfg(feature = "decode")]
    #[cfg_attr(docsrs, doc(cfg(feature = "decode")))]
    pub fn decode(&self) -> Result<Bitmap, DecodeError> {
        let data = self.data.as_deref().ok_or(DecodeError::NotCaptured)?;
        match self.protocol {
            GraphicsProtocol::Kitty => self.decode_kitty(data),
            GraphicsProtocol::Sixel => decode_sixel(data, self.background_select != 1),
        }
    }

    #[cfg(feature = "decode")]
    fn decode_kitty(&self, data: &[u8]) -> Result<Bitmap, DecodeError> {
        // Only a direct transmission carries pixels. The others name a
        // path or a shared-memory object, so decoding the body decodes the
        // *name* — which is how a payload once reported the ASCII of `/tmp`
        // as an image (#402). An unknown medium is refused for the same
        // reason `f=` does: guessing is what produced that bug.
        if let Some(reason) = match self.transmission {
            None | Some(GraphicsTransmission::Direct) => None,
            Some(GraphicsTransmission::File) => Some("kitty t=f (file transmission)"),
            Some(GraphicsTransmission::TempFile) => Some("kitty t=t (temporary-file transmission)"),
            Some(GraphicsTransmission::SharedMemory) => {
                Some("kitty t=s (shared-memory transmission)")
            }
            Some(GraphicsTransmission::Other(_)) => Some("an unknown kitty t= transmission"),
        } {
            return Err(DecodeError::Unsupported(reason));
        }
        let (channels, has_alpha) = match self.format {
            GraphicsFormat::Rgb => (3usize, false),
            GraphicsFormat::Rgba => (4usize, true),
            GraphicsFormat::Png => return Err(DecodeError::Unsupported("kitty f=100 (PNG)")),
            other => {
                return Err(DecodeError::Unsupported(match other {
                    GraphicsFormat::Sixel => "a sixel stream sent as kitty data",
                    _ => "an unknown kitty f= format",
                }))
            }
        };
        if !self.action.carries_image() {
            return Err(DecodeError::NoImage(self.action));
        }
        let (width, height) = self.size.ok_or(DecodeError::Malformed(
            "a kitty transmission without s= and v=",
        ))?;
        if width == 0 || height == 0 {
            return Err(DecodeError::Malformed(
                "a kitty transmission declaring a zero dimension",
            ));
        }
        // The declared size is computed *before* the payload is touched,
        // because it is what bounds the inflate below. The other way round —
        // as this was — leaves `decompress_to_vec_zlib` free to allocate
        // whatever the compressed bytes expand to, and zlib reaches about
        // 1000:1, so a payload inside the capture bound could ask for
        // gigabytes.
        if width as usize > MAX_DECODED_WIDTH || height as usize > MAX_DECODED_HEIGHT {
            return Err(DecodeError::TooLarge(
                "a kitty transmission declaring more than 4096x4096",
            ));
        }
        let wanted = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(channels))
            .ok_or(DecodeError::Malformed("a declared size that overflows"))?;
        let raw = decode_chunked_base64(data).ok_or(DecodeError::Malformed("bad base64"))?;
        let raw = if self.compressed {
            // kitty loads compressed data as it loads raw data, into a
            // buffer of the declared size plus KITTY_COMPRESSED_SLACK, and
            // refuses a load that outgrows it before it inflates anything
            // (#810). Within the buffer, what the data inflates to decides.
            if raw.len() > wanted.saturating_add(KITTY_COMPRESSED_SLACK) {
                return Err(DecodeError::Malformed(
                    "zlib data more than the 1024 bytes past its declared size that kitty \
                     loads (\"Too much data\")",
                ));
            }
            // Nothing past the declared size is ever read, so nothing past it
            // needs inflating.
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&raw, wanted).map_err(|_| {
                DecodeError::Malformed("zlib data that would not inflate within the declared size")
            })?
        } else {
            raw
        };
        if raw.len() < wanted {
            return Err(DecodeError::Malformed(
                "fewer bytes than the declared size needs",
            ));
        }
        // Raw data past the declared size is what kitty's load buffer
        // decides (#767): kitty keeps KITTY_RAW_SLACK bytes of room past it
        // and refuses a load that outgrows them, and within them it never
        // reads the surplus, so neither is it decoded here. Refusing every
        // surplus byte refused what kitty draws. Inflated data is already
        // held to the size exactly above, as kitty's inflate holds it.
        if raw.len() > wanted.saturating_add(KITTY_RAW_SLACK) {
            return Err(DecodeError::Malformed(
                "raw data more than the 10 bytes past its declared size that kitty loads \
                 (\"Too much data\")",
            ));
        }
        let mut pixels = Vec::with_capacity(wanted / channels);
        for chunk in raw[..wanted].chunks_exact(channels) {
            pixels.push([
                chunk[0],
                chunk[1],
                chunk[2],
                if has_alpha { chunk[3] } else { 0xff },
            ]);
        }
        Ok(Bitmap {
            width,
            height,
            pixels,
        })
    }

    pub(crate) fn place(&mut self, at: (u16, u16)) {
        self.at = at;
    }
}

/// The pixels one payload depicted.
///
/// A decoded image, not a rendering: termlens never composites this onto the
/// screen grid, and the grid never mentions it. It exists so an assertion can
/// be about the picture — "the day at week 30 is Primer's brightest green" —
/// rather than about its size in bytes.
#[cfg(feature = "decode")]
#[cfg_attr(docsrs, doc(cfg(feature = "decode")))]
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    width: u32,
    height: u32,
    pixels: Vec<[u8; 4]>,
}

#[cfg(feature = "decode")]
impl fmt::Debug for Bitmap {
    /// The dimensions, never the pixels: a screen's worth of them in a
    /// timeout error is a log nobody can read.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bitmap {}x{}", self.width, self.height)
    }
}

#[cfg(feature = "decode")]
impl Bitmap {
    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixel at `(x, y)` as RGBA, or `None` when out of bounds.
    ///
    /// Alpha is `0` for a sixel pixel the terminal leaves as it found it —
    /// sixel has no alpha channel, so "transparent" there means "left as
    /// the terminal found it", which is exactly the distinction an
    /// assertion about a rounded corner needs. Which pixels those are is
    /// the header's choice, its background select (`P2`) (#766). At 1
    /// (`ESC P 0;1;0 q`), every pixel no sixel painted. Otherwise, as in
    /// `ESC P q`, xterm and Windows Terminal first fill the area that the
    /// raster attributes before the first sixel declare with colour
    /// register 0 — opaque black unless the image redefines it — and only
    /// what no sixel painted outside that area is left. An application
    /// that forgets `P2=1` has its corners drawn, and decoded, black.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y as usize) * (self.width as usize) + (x as usize);
        self.pixels.get(index).copied()
    }

    /// Every distinct colour in the image, with how many pixels carry it,
    /// most common first.
    ///
    /// The shape of most assertions about a chart: how many greens, and is
    /// the brightest one the one the palette names.
    ///
    /// **Ties are broken by first appearance**, in raster order (left to
    /// right, top to bottom), so the result is fully determined by the image
    /// and `colours()[0]` has one answer — a test harness must not hand back
    /// a different order on a different run. Linear in the pixel count: a
    /// 512x512 screenshot costs milliseconds, not the seconds a per-pixel
    /// scan of the distinct set used to.
    #[must_use]
    pub fn colours(&self) -> Vec<([u8; 4], u32)> {
        use std::collections::HashMap;

        // One pass, remembering where each colour first appeared so that
        // equal counts have an order the caller can rely on.
        let mut counts: HashMap<[u8; 4], (u32, usize)> = HashMap::new();
        for (index, pixel) in self.pixels.iter().enumerate() {
            counts
                .entry(*pixel)
                .and_modify(|(count, _)| *count += 1)
                .or_insert((1, index));
        }
        let mut seen: Vec<([u8; 4], u32, usize)> = counts
            .into_iter()
            .map(|(colour, (count, first))| (colour, count, first))
            .collect();
        // Count descending, then first appearance: a total order, so the
        // sort's own stability is not what the determinism rests on.
        seen.sort_unstable_by_key(|&(_, count, first)| (std::cmp::Reverse(count), first));
        seen.into_iter()
            .map(|(colour, count, _)| (colour, count))
            .collect()
    }
}

/// The largest image [`GraphicsPayload::decode`] will build.
///
/// Every size in a payload is chosen by the program under test: kitty
/// declares `s=`/`v=` and may arrive zlib-compressed, and sixel declares its
/// raster attributes, names colour registers by index, and repeats a byte
/// `!n` times. Each of those turns a handful of bytes into a request for
/// tens of gigabytes if it is trusted — `!4294967295~` is twelve bytes, and
/// a declared `65535x65535` is about twenty.
///
/// 4096x4096 is far beyond what any terminal can place, and 64 MiB of RGBA
/// once built, so a real image is never refused by it.
#[cfg(feature = "decode")]
const MAX_DECODED_WIDTH: usize = 4096;
/// See [`MAX_DECODED_WIDTH`].
#[cfg(feature = "decode")]
const MAX_DECODED_HEIGHT: usize = 4096;
/// Colour registers a sixel may name. `#n` gives the index directly, so it
/// is attacker-chosen; the common maximum is 256 and no terminal goes past
/// this.
#[cfg(feature = "decode")]
const MAX_SIXEL_REGISTERS: usize = 65_536;
/// The bytes of raw kitty data (`f=24`, `f=32`, no `o=z`) a payload may
/// carry past its declared size and still be drawn: kitty loads it into a
/// buffer of the declared size plus 10 (`initialize_load_data`,
/// `graphics.c`), aborts a load past that with `EFBIG`, "Too much data"
/// (`load_image_data`), and reads only the declared size of one within it
/// (#767).
#[cfg(feature = "decode")]
const KITTY_RAW_SLACK: usize = 10;
/// The bytes of zlib-compressed kitty data (`o=z` with `f=24` or `f=32`) a
/// payload may carry past its declared size: kitty loads it into a buffer
/// of the declared size plus 1024 (`initialize_load_data`, `graphics.c`),
/// as it loads raw data into one plus 10, and aborts a load past that with
/// `EFBIG`, "Too much data" (`load_image_data`), before inflating it
/// (#810). Only padding makes a payload that long: deflate output for a
/// picture is far smaller than the picture.
#[cfg(feature = "decode")]
const KITTY_COMPRESSED_SLACK: usize = 1024;

/// Why a payload could not be decoded.
#[cfg(feature = "decode")]
#[cfg_attr(docsrs, doc(cfg(feature = "decode")))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// The payload fell past the capture bound, so its bytes were counted
    /// but not kept. Raise the bound with
    /// [`TerminalBuilder::capture_graphics`](crate::TerminalBuilder::capture_graphics).
    NotCaptured,
    /// The action carries no image at all — a delete, or a bare placement of
    /// something transmitted earlier.
    NoImage(GraphicsAction),
    /// A well-formed payload in an encoding termlens does not decode.
    Unsupported(&'static str),
    /// The payload contradicts itself or the protocol.
    Malformed(&'static str),
    /// The payload asks for more memory than termlens will spend on one
    /// image. Not a judgement about the picture: it is a refusal to let a
    /// size the program under test chose decide how much this allocates.
    TooLarge(&'static str),
}

#[cfg(feature = "decode")]
impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::NotCaptured => f.write_str(
                "the payload was counted but not kept — raise TerminalBuilder::capture_graphics",
            ),
            DecodeError::NoImage(action) => {
                write!(f, "a {action:?} action carries no image data")
            }
            DecodeError::Unsupported(what) => write!(f, "termlens does not decode {what}"),
            DecodeError::Malformed(what) => write!(f, "the payload carries {what}"),
            DecodeError::TooLarge(what) => write!(f, "termlens will not decode {what}"),
        }
    }
}

#[cfg(feature = "decode")]
impl std::error::Error for DecodeError {}

/// Decode the base64 body of a kitty transmission, joined from its chunks.
///
/// kitty decodes each escape's payload on its own (`base64_decode8`, per
/// escape, in `parse-graphics-command.h`), so every chunk may end in its own
/// padding: `/w==` then `AAA=` is two pixels' worth, not malformed (#637).
/// The protocol has every chunk but the last be "a size that is a multiple
/// of 4" (its "Remote client" section), so a chunk boundary always falls on
/// a four-byte quantum of the joined body, and a quantum that ends in `=`
/// ends a chunk: decoding the body a padded quantum at a time decodes it as
/// kitty does, with no record of where the chunks were — which a saved
/// screen's JSON never carried. Padding anywhere else is still refused.
#[cfg(feature = "decode")]
fn decode_chunked_base64(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 2);
    let mut rest = data;
    while !rest.is_empty() {
        let end = rest
            .chunks(4)
            .position(|quantum| quantum.len() == 4 && quantum[3] == b'=')
            .map_or(rest.len(), |at| (at + 1) * 4);
        out.extend(crate::emu::decode_base64(&rest[..end])?);
        rest = &rest[end..];
    }
    Some(out)
}

/// Decode a sixel data stream — everything after the `q` that closes the
/// DCS header — into pixels.
///
/// The format in one paragraph: raster attributes (`"Pan;Pad;Ph;Pv`)
/// declare the size; `#n;2;r;g;b` defines colour register `n` in percent;
/// `#n` selects it; a byte `?`..`~` paints the six pixels of the current
/// band whose bits it sets with the selected register; `!<count>` repeats
/// the next such byte; `$` returns to the left margin within the band; `-`
/// ends the band. [`SixelParser`] reads it. Each pixel takes its register's
/// colour as the stream ends, not as it is painted (#842).
///
/// With `background`, what the header's background select asks for, the
/// first sixel finds the size declared until then filled with colour
/// register 0 (#766).
#[cfg(feature = "decode")]
fn decode_sixel(data: &[u8], background: bool) -> Result<Bitmap, DecodeError> {
    /// The VT340's colour map in percent, registers 0 to 15, as vt340test
    /// measured it on the hardware (`colormap/colormap.md`) and xterm seeds
    /// it (`graphics.c`, `case 340`). A sixel that never defines a register
    /// draws in these, so an image that defines none is not 0 pixels tall
    /// (#699).
    const VT340_COLOUR_MAP: [[u32; 3]; 16] = [
        [0, 0, 0],
        [20, 20, 80],
        [80, 13, 13],
        [20, 80, 20],
        [80, 20, 80],
        [20, 80, 80],
        [80, 80, 20],
        [53, 53, 53],
        [26, 26, 26],
        [33, 33, 60],
        [60, 26, 26],
        [33, 60, 33],
        [60, 33, 60],
        [33, 60, 60],
        [60, 60, 33],
        [80, 80, 80],
    ];
    /// What every register past the map holds: xterm zeroes the whole
    /// table before seeding it, which is opaque black, not "no colour".
    const BLACK: [u8; 4] = [0, 0, 0, 0xff];

    fn percent(value: u32) -> u8 {
        // Sixel colour components are percentages, and the rounding has to
        // match what a terminal does or every assertion lands one off. A
        // definition with a component over 100 never gets here.
        ((value.min(100) * 255 + 50) / 100) as u8
    }
    fn rgb([r, g, b]: [u32; 3]) -> [u8; 4] {
        [percent(r), percent(g), percent(b), 0xff]
    }

    let mut declared = (0, 0);
    // What was declared when the first sixel arrived.
    let mut filled = None;
    let mut registers: Vec<[u8; 4]> = (0..256)
        .map(|index| VT340_COLOUR_MAP.get(index).copied().map_or(BLACK, rgb))
        .collect();
    // The VT340 draws in the last entry of its map until the image selects
    // a register: 15, the grey of its bold foreground. xterm starts on 3,
    // under a `FIXME` that calls it a guess (`graphics_sixel.c`); Windows
    // Terminal's sixel parser starts on 15 as well.
    let mut current: u16 = 15;
    // Rows of runs, grown as the data addresses them: a sixel need not
    // declare its size, and one that does can still overrun it. A pixel
    // holds the register it was painted with, not that register's colour:
    // xterm's `set_sixel` stores the register number (`graphics_sixel.c`)
    // and `refresh_graphic` draws each pixel from the colour table as it
    // stands (`graphics.c`), so a register redefined after painting
    // repaints every pixel drawn with it. Resolving the colour at paint time
    // decoded one register in two colours (#842).
    let mut rows: Vec<Vec<Option<u16>>> = Vec::new();
    let mut band_top = 0usize;
    let mut x = 0usize;

    let mut parser = SixelParser::default();
    for &byte in data {
        let step = parser.feed(byte);
        match step.record {
            Some(SixelRecord::Raster { width, height }) => {
                declared = (width.max(declared.0), height.max(declared.1));
            }
            Some(SixelRecord::Select(index)) => {
                let index = index as usize;
                if index >= MAX_SIXEL_REGISTERS {
                    return Err(DecodeError::TooLarge(
                        "a sixel colour register index past 65536",
                    ));
                }
                if index >= registers.len() {
                    registers.resize(index + 1, BLACK);
                }
                // Below `MAX_SIXEL_REGISTERS`, refused above, so it fits.
                current = index as u16;
            }
            Some(SixelRecord::Rgb(components)) => {
                registers[usize::from(current)] = rgb(components);
            }
            // Only RGB is defined here, and a guessed conversion would put
            // wrong colours into an assertion that reads as exact.
            Some(SixelRecord::Hls) => return Err(DecodeError::Unsupported("sixel HLS colours")),
            None => {}
        }
        match step.command {
            Some(SixelCommand::Sixel { bits, count }) => {
                filled.get_or_insert(declared);
                let end = x.saturating_add(count as usize);
                // `?` sets no pixel: it moves on, however far, and an image
                // is as wide as what is painted in it (#961).
                if bits != 0 && end > MAX_DECODED_WIDTH {
                    return Err(DecodeError::TooLarge("a sixel wider than 4096 pixels"));
                }
                for bit in (0..6).filter(|bit| bits & (1 << bit) != 0) {
                    let y = band_top + bit;
                    if y >= MAX_DECODED_HEIGHT {
                        return Err(DecodeError::TooLarge("a sixel taller than 4096 pixels"));
                    }
                    if rows.len() <= y {
                        rows.resize(y + 1, Vec::new());
                    }
                    let row = &mut rows[y];
                    if row.len() < end {
                        row.resize(end, None);
                    }
                    row[x..end].fill(Some(current));
                }
                x = end;
            }
            Some(SixelCommand::Return) => x = 0,
            Some(SixelCommand::NextBand) => {
                band_top += 6;
                x = 0;
            }
            None => {}
        }
    }

    // xterm's size: the larger of the declared and the painted extent on
    // each axis. xterm's `graphics_sixel.c` grows the image to the raster
    // attributes when it reads them, and `set_sixel` grows it to every pixel
    // painted past them, so what a sixel paints beyond its declared size is
    // kept (#638). A row grows only to the pixel painted in it, and is
    // already within the 4096 cap.
    let painted_width = rows.iter().map(Vec::len).max().unwrap_or(0) as u32;
    let width = painted_width.max(declared.0);
    let height = (rows.len() as u32).max(declared.1);
    // The declared raster attributes reach this allocation without the pixel
    // data being touched at all, so a payload declaring 65535x65535 and
    // painting nothing still asks for about 17 GB.
    if width as usize > MAX_DECODED_WIDTH || height as usize > MAX_DECODED_HEIGHT {
        return Err(DecodeError::TooLarge(
            "a sixel declaring more than 4096x4096",
        ));
    }
    // Every pixel through the registers as the image left them. xterm and
    // Windows Terminal fill the background with register 0 itself, not its
    // colour, and draw it through the palette, just as they draw a painted
    // pixel (#842). Raster attributes that no sixel follows are filled as
    // Windows Terminal fills them, at the end. xterm's
    // `init_sixel_background` fills the first row whatever the height, so
    // also where only a width is declared.
    let (fill_width, fill_height) = match filled.unwrap_or(declared) {
        (width, height) if background => (width as usize, height.max(1) as usize),
        _ => (0, 0),
    };
    let mut pixels = Vec::with_capacity((width as usize).saturating_mul(height as usize));
    for y in 0..height as usize {
        for x in 0..width as usize {
            pixels.push(
                rows.get(y)
                    .and_then(|row| row.get(x))
                    .copied()
                    .flatten()
                    .map(|register| registers[usize::from(register)])
                    .unwrap_or(if x < fill_width && y < fill_height {
                        registers[0]
                    } else {
                        // Untouched: sixel has no alpha, so a pixel never
                        // painted is the terminal's own background showing
                        // through, which is not a colour we may invent.
                        [0, 0, 0, 0]
                    }),
            );
        }
    }
    Ok(Bitmap {
        width,
        height,
        pixels,
    })
}

/// Inline graphics payloads the application transmitted, as observed at one
/// snapshot.
///
/// Read it from a [`Screen`](crate::Screen) via
/// [`Screen::graphics`](crate::Screen::graphics). The counters are
/// cumulative and monotonic, so a test takes a delta around an action rather
/// than resetting a gauge; [`payloads`](Self::payloads) is the bounded tail
/// of what was captured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GraphicsSeen {
    pub(crate) counts: GraphicsCounts,
    pub(crate) payloads: Arc<Vec<GraphicsPayload>>,
}

impl GraphicsSeen {
    pub(crate) fn new(counts: GraphicsCounts, payloads: Arc<Vec<GraphicsPayload>>) -> Self {
        Self { counts, payloads }
    }
}

/// The cumulative counters, kept by the sequence tracker as bytes arrive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct GraphicsCounts {
    pub(crate) kitty: u32,
    pub(crate) sixel: u32,
    pub(crate) deletes: u32,
    pub(crate) bytes: u64,
}

impl GraphicsCounts {
    /// Count one completed payload. Bytes are counted for every action —
    /// a delete costs the wire something too — but only an action that
    /// carries a picture counts as an image.
    pub(crate) fn record(&mut self, payload: &GraphicsPayload) {
        self.bytes += payload.bytes();
        if payload.action() == GraphicsAction::Delete {
            self.deletes += 1;
        }
        if !payload.action().carries_image() {
            return;
        }
        match payload.protocol() {
            GraphicsProtocol::Kitty => self.kitty += 1,
            GraphicsProtocol::Sixel => self.sixel += 1,
        }
    }
}

impl GraphicsSeen {
    /// Kitty images transmitted (`APC G … ST`).
    ///
    /// **Images, not escapes.** A transmission split across the protocol's
    /// 4096-byte chunks is one image, and an action carrying no picture — a
    /// delete above all — is not one at all. Nor is an upload abandoned
    /// before its last chunk: a delete aborts one, as the protocol requires,
    /// and so does a sixel or a hard reset (`RIS`) arriving in the middle —
    /// and so does a query with `m=1`, after which kitty refuses the next
    /// chunk as well.
    #[must_use]
    pub fn kitty(&self) -> u32 {
        self.counts.kitty
    }

    /// Sixel images transmitted (`DCS q … ST`).
    #[must_use]
    pub fn sixel(&self) -> u32 {
        self.counts.sixel
    }

    /// Images of either protocol.
    #[must_use]
    pub fn total(&self) -> u32 {
        self.counts.kitty + self.counts.sixel
    }

    /// Kitty delete commands (`a=d`) — images taken *off* the screen.
    ///
    /// Counted apart from [`total`](Self::total) because a delete carries no
    /// picture: an application that tears down what it drew and one that
    /// draws twice as much are opposite behaviours, and folding them
    /// together made the difference invisible.
    #[must_use]
    pub fn deletes(&self) -> u32 {
        self.counts.deletes
    }

    /// True when the application has transmitted no inline graphics at all.
    ///
    /// Deletes do not count: an application whose only graphics traffic is a
    /// teardown has drawn nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Total payload bytes across both protocols and every action, counted
    /// the same way for each: everything between the introducer and the
    /// terminator. The chunks of an abandoned upload count too, since they
    /// crossed the wire.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.counts.bytes
    }

    /// The payloads themselves, oldest first — what went out, where it was
    /// placed, and, with the `decode` feature, what it depicted.
    ///
    /// Bounded, like scrollback: the most recent payloads within the capture
    /// bound, which
    /// [`TerminalBuilder::capture_graphics`](crate::TerminalBuilder::capture_graphics)
    /// sets. The counters above stay truthful whatever the bound, so a test
    /// that only counts is never affected by one.
    #[must_use]
    pub fn payloads(&self) -> &[GraphicsPayload] {
        &self.payloads
    }

    /// The most recent payload, if any.
    #[must_use]
    pub fn last(&self) -> Option<&GraphicsPayload> {
        self.payloads.last()
    }

    /// Counters without payloads, for tests that assemble a `TermState` by
    /// hand rather than driving an emulator.
    #[cfg(test)]
    pub(crate) fn for_test(kitty: u32, sixel: u32, deletes: u32, bytes: u64) -> Self {
        Self {
            counts: GraphicsCounts {
                kitty,
                sixel,
                deletes,
                bytes,
            },
            payloads: Arc::new(Vec::new()),
        }
    }
}

/// Where an image lands, as far as its escape says: what the emulator needs
/// to move the cursor past it the way the terminal it simulates does (#588).
///
/// Kept beside the payload rather than in it: the payload's fields are its
/// JSON, which a saved screen promises not to change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// kitty's `c=`, `r=`: the placement's size in cells, 0 when the escape
    /// leaves it to the image's size, as kitty reads a missing key.
    pub(crate) cols: u32,
    pub(crate) rows: u32,
    /// kitty's `w=`, `h=`, `x=`, `y=`: the source rectangle within the image,
    /// 0 for the whole image.
    pub(crate) src_width: u32,
    pub(crate) src_height: u32,
    pub(crate) src_x: u32,
    pub(crate) src_y: u32,
    /// kitty's `X=`, `Y=`: the offset within the first cell, in pixels.
    pub(crate) cell_x: u32,
    pub(crate) cell_y: u32,
    /// kitty: whether a placement moves the cursor at all. `C=1` asks it not
    /// to, and neither a Unicode-placeholder placement (a nonzero `U=`) nor
    /// one relative to another image (a nonzero `P=`) moves it. kitty reads
    /// both by value, so `P=0` and `U=0` name no parent and no placeholder.
    /// Nor does an `a=p` of an image kitty holds no data for (#940).
    pub(crate) moves: bool,
    /// Whether it puts an image on the screen (#988): an upload alone does
    /// not, nor an `a=p` of an image kitty holds no data for, nor a
    /// Unicode-placeholder placement, which the characters show later.
    pub(crate) shows: bool,
    /// sixel: how far down the image goes.
    pub(crate) sixel: SixelExtent,
    /// kitty's `a=d`: the image ids, first to last, whose images the delete
    /// frees, so that a later `a=p` of one is not sized from an image kitty
    /// has forgotten (#672). `None` for every other escape, and for a delete
    /// whose effect depends on placements termlens does not track.
    pub(crate) forgets: Option<(u32, u32)>,
    /// kitty's `I=`: the image number the escape names, 0 when it names
    /// none. A transmission creates a new image under it, and a placement
    /// that gives no `i=` places the newest image sent with it (#696).
    pub(crate) number: u32,
}

/// How far down a sixel image goes, which is what moves the cursor past it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SixelExtent {
    /// The image's height in pixels as xterm measures it, the larger of the
    /// raster attributes' and the painted rows'.
    pub(crate) height: u32,
    /// The height at the last `-`, in pixels, and no further down than the
    /// band which that ended.
    pub(crate) fed: u32,
    /// How many `-` the data holds. xterm makes room for the image at each
    /// (#929).
    pub(crate) feeds: u32,
}

/// A payload under construction, owned by the sequence tracker: kitty splits
/// one image across escapes, so a payload is not complete until a kitty
/// escape arrives without `m=1` — and it is [abandoned](Self::abandon)
/// instead if a delete, a sixel or a hard reset arrives first.
#[derive(Debug)]
pub(crate) struct GraphicsBuilder {
    protocol: Option<GraphicsProtocol>,
    action: GraphicsAction,
    format: GraphicsFormat,
    compressed: bool,
    transmission: Option<GraphicsTransmission>,
    id: Option<u32>,
    size: Option<(u32, u32)>,
    cells: Option<(u16, u16)>,
    chunks: u32,
    bytes: u64,
    data: Vec<u8>,
    /// Set once any chunk arrived past the capture bound. The payload then
    /// reports no data at all rather than a prefix of one.
    dropped: bool,
    placement: Placement,
    /// sixel's `P2`, from its header (#766).
    background_select: u32,
}

impl Default for GraphicsBuilder {
    fn default() -> Self {
        Self {
            protocol: None,
            action: GraphicsAction::Other,
            format: GraphicsFormat::Rgba,
            compressed: false,
            transmission: None,
            id: None,
            size: None,
            cells: None,
            chunks: 0,
            bytes: 0,
            data: Vec::new(),
            dropped: false,
            placement: Placement::default(),
            background_select: 0,
        }
    }
}

impl GraphicsBuilder {
    /// Take on the facts of a kitty control block. Only the first escape of
    /// a chunked transmission carries one; the continuations carry `m=` and
    /// nothing else, so nothing here overwrites what is already known.
    pub(crate) fn kitty(&mut self, control: &KittyControl) {
        if self.protocol.is_none() {
            self.protocol = Some(GraphicsProtocol::Kitty);
            self.action = match control.flag(b'a') {
                // `a=t`, transmit only, is the protocol's default: a
                // transmission that names no action shows nothing (#588).
                Some(b't') | None => GraphicsAction::Transmit,
                Some(b'p') => GraphicsAction::Place,
                Some(b'T') => GraphicsAction::TransmitAndPlace,
                Some(b'd') => GraphicsAction::Delete,
                Some(_) => GraphicsAction::Other,
            };
            self.format = match control.number(b'f') {
                Some(24) => GraphicsFormat::Rgb,
                // 32 is the protocol's default.
                Some(32) | None => GraphicsFormat::Rgba,
                Some(100) => GraphicsFormat::Png,
                Some(other) => GraphicsFormat::Other(other),
            };
            self.compressed = control.flag(b'o') == Some(b'z');
            self.transmission = control.flag(b't').map(GraphicsTransmission::from_code);
            self.id = control.number(b'i');
            self.size = match (control.number(b's'), control.number(b'v')) {
                (Some(width), Some(height)) => Some((width, height)),
                _ => None,
            };
            let value = |key: u8| control.number(key).unwrap_or(0);
            // kitty reads a side that is missing as 0, too. In the escapes
            // about an animation the two are numbers of frames.
            let [cols, rows] = b"cr".map(|key| u16::try_from(value(key)).unwrap_or(u16::MAX));
            let sized = (cols, rows) != (0, 0) && self.action != GraphicsAction::Other;
            self.cells = sized.then_some((cols, rows));
            self.placement = Placement {
                cols: value(b'c'),
                rows: value(b'r'),
                src_width: value(b'w'),
                src_height: value(b'h'),
                src_x: value(b'x'),
                src_y: value(b'y'),
                cell_x: value(b'X'),
                cell_y: value(b'Y'),
                moves: value(b'C') != 1 && value(b'U') == 0 && value(b'P') == 0,
                shows: value(b'U') == 0
                    && matches!(
                        self.action,
                        GraphicsAction::Place | GraphicsAction::TransmitAndPlace
                    ),
                sixel: SixelExtent::default(),
                forgets: None,
                number: value(b'I'),
            };
            if self.action == GraphicsAction::Delete {
                self.placement.forgets = forgets(control);
            }
        }
    }

    /// [`kitty`](Self::kitty) on the keys of a control block, unparsed.
    #[cfg(test)]
    pub(crate) fn kitty_keys(&mut self, keys: &[u8]) {
        self.kitty(&KittyControl::parse(keys, true).expect("a control block kitty reads"));
    }

    /// Take on the facts of a sixel header: the raster attributes are inside
    /// the data, so only the protocol is settled here. Nothing else is
    /// reset, so the builder must hold no kitty upload — the tracker
    /// abandons one first.
    ///
    /// `meter` has measured the whole stream, every byte of it: the size and
    /// the height the cursor moves by are facts about the image, kept
    /// exactly whatever the capture bound keeps of its data (#635).
    pub(crate) fn sixel(&mut self, meter: &SixelMeter) {
        self.protocol = Some(GraphicsProtocol::Sixel);
        self.action = GraphicsAction::TransmitAndPlace;
        self.format = GraphicsFormat::Sixel;
        self.size = meter.declared();
        self.background_select = meter.background_select();
        self.placement.sixel = meter.extent;
        self.placement.shows = meter.extent.height > 0;
    }

    /// [`sixel`](Self::sixel) and one [`chunk`](Self::chunk) of `data`,
    /// measured whole — the shape the tracker hands a sixel over in.
    #[cfg(test)]
    pub(crate) fn sixel_chunk(&mut self, bytes: u64, data: &[u8], complete: bool, cap: usize) {
        self.sixel(&SixelMeter::over(data));
        self.chunk(bytes, data, complete, cap);
    }

    /// Add one escape's worth of wire cost and image data.
    ///
    /// `complete` is false when the capture bound cut this chunk short, and
    /// `cap` bounds the payload as a whole — a kitty transmission arrives as
    /// one escape per 4096 bytes, so a bound applied per escape would let a
    /// thousand-chunk image retain a thousand times the budget.
    ///
    /// The counts stay exact either way; past the bound the data is dropped
    /// entirely rather than kept as a prefix that would decode into a
    /// plausible-looking wrong picture.
    pub(crate) fn chunk(&mut self, bytes: u64, data: &[u8], complete: bool, cap: usize) {
        self.chunks += 1;
        self.bytes += bytes;
        let fits = self.data.len().saturating_add(data.len()) <= cap;
        if complete && fits && !self.dropped {
            self.data.extend_from_slice(data);
        } else {
            self.dropped = true;
            self.data = Vec::new();
        }
    }

    /// Whether a payload is under way: a kitty upload whose last chunk has
    /// not arrived. A sixel is begun and finished by one terminator, so it
    /// is never left in progress.
    pub(crate) fn in_progress(&self) -> bool {
        self.protocol.is_some()
    }

    /// [`finish_placed`](Self::finish_placed) without the placement.
    #[cfg(test)]
    pub(crate) fn finish(&mut self) -> Option<GraphicsPayload> {
        self.finish_placed().map(|(payload, _)| payload)
    }

    /// Finish the payload, with where it lands. `at` is stamped later, by
    /// the emulator, once the grid has caught up with the terminator.
    pub(crate) fn finish_placed(&mut self) -> Option<(GraphicsPayload, Placement)> {
        let protocol = self.protocol.take()?;
        let placement = self.placement;
        let payload = GraphicsPayload {
            protocol,
            action: self.action,
            format: self.format,
            compressed: self.compressed,
            transmission: self.transmission,
            id: self.id,
            size: self.size,
            cells: self.cells,
            chunks: self.chunks,
            bytes: self.bytes,
            at: (0, 0),
            data: (!self.dropped)
                .then(|| Arc::from(std::mem::take(&mut self.data).into_boxed_slice())),
            background_select: self.background_select,
        };
        *self = Self::default();
        Some((payload, placement))
    }

    /// Drop a transmission that will never complete, handing back the wire
    /// bytes its chunks already cost. Nothing of it becomes a payload: the
    /// protocol aborts the upload, so there is no image to report. The bytes
    /// are another matter — they crossed the wire, and
    /// [`GraphicsSeen::bytes`] counts traffic, not pictures.
    pub(crate) fn abandon(&mut self) -> u64 {
        let spent = self.bytes;
        *self = Self::default();
        spent
    }
}

/// A sixel stream, read a byte at a time as xterm's `parse_sixel_char`
/// (`graphics_sixel.c`) reads it.
///
/// A decode and the [`SixelMeter`] both read through it, so the image and
/// the row the text goes on from cannot disagree, and what xterm makes of
/// malformed data is said once (#938, #939, #961):
///
/// - White space may stand anywhere, inside a number too.
/// - A record, a `"` or a `#` with its parameters, takes effect at the byte
///   after it. One that the stream ends in has none.
/// - A record xterm refuses has none either, and the byte at which xterm
///   finds the error is dropped: it paints nothing and ends no band.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SixelParser {
    state: SixelState,
    /// The number being read, `None` before its first digit.
    number: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SixelState {
    #[default]
    Ground,
    /// After `!`.
    Repeat,
    /// In parameter `index` of `"Pan;Pad;Ph;Pv`.
    Raster { index: usize, size: [u32; 2] },
    /// In parameter `index` of `#Pc;Pu;Px;Py;Pz`, with `values` those after
    /// the register.
    Colour { index: usize, values: [u32; 4] },
}

/// What a byte of the stream completes: first the record before it, which it
/// ends, then what it says itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SixelStep {
    record: Option<SixelRecord>,
    command: Option<SixelCommand>,
}

// Only a decode reads the colours and the repeat count.
#[cfg_attr(not(feature = "decode"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SixelRecord {
    /// The size raster attributes declare, a side they do not name being 0.
    Raster { width: u32, height: u32 },
    /// `#Pc`, alone or before a definition: the register now in use.
    Select(u32),
    /// The register in use, defined in RGB, in percent.
    Rgb([u32; 3]),
    /// The register in use, defined in HLS.
    Hls,
}

#[cfg_attr(not(feature = "decode"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SixelCommand {
    /// `?` to `~`: `count` columns of six pixels, the low bit the top one.
    Sixel { bits: u8, count: u32 },
    /// `$`, back to the left edge.
    Return,
    /// `-`, to the next band.
    NextBand,
}

impl SixelParser {
    fn feed(&mut self, byte: u8) -> SixelStep {
        let nothing = SixelStep::default();
        match byte {
            b'0'..=b'9' => {
                let number = self.number.unwrap_or(0).saturating_mul(10);
                self.number = Some(number.saturating_add(u32::from(byte - b'0')));
                return nothing;
            }
            b'\t'..=b'\r' | b' ' => return nothing,
            // Skipped like white space, except that it ends a repeat.
            b'\0' => {
                if self.state == SixelState::Repeat {
                    self.state = SixelState::Ground;
                }
                return nothing;
            }
            _ => {}
        }
        let number = self.number.take();
        let record = match self.state {
            SixelState::Ground => None,
            SixelState::Repeat => {
                self.state = SixelState::Ground;
                // "If the repeat count is zero or omitted, it is treated as
                // 1" (#698). Anything but a sixel is dropped, and the
                // repeat with it.
                let command = (b'?'..=b'~').contains(&byte).then(|| SixelCommand::Sixel {
                    bits: byte - b'?',
                    count: number.unwrap_or(0).max(1),
                });
                return SixelStep {
                    record: None,
                    command,
                };
            }
            SixelState::Raster { index, mut size } => {
                match index {
                    // An empty side is 1, as a zero one is.
                    2 | 3 => size[index - 2] = number.unwrap_or(0).max(1),
                    // The pixel's aspect ratio, which xterm draws as 1:1
                    // whatever it says, and a fifth, which it ignores.
                    0 | 1 | 4 => {}
                    _ => return self.refuse(),
                }
                if byte == b';' {
                    let index = index + 1;
                    self.state = SixelState::Raster { index, size };
                    return nothing;
                }
                let [width, height] = size;
                Some(SixelRecord::Raster { width, height })
            }
            SixelState::Colour { index, mut values } => {
                let mut record = None;
                match (index, number) {
                    // xterm goes on reading the register: everything up to
                    // its first digit is dropped.
                    (0, None) => return nothing,
                    (0, Some(register)) => record = Some(SixelRecord::Select(register)),
                    (1..=4, Some(value)) => values[index - 1] = value,
                    // One too many, but xterm finds the error only at the
                    // byte that ends the list, or at the end of a seventh.
                    (5, _) => {}
                    _ => return self.refuse(),
                }
                if byte == b';' {
                    let index = index + 1;
                    self.state = SixelState::Colour { index, values };
                    return SixelStep {
                        record,
                        command: None,
                    };
                }
                match index {
                    0 => record,
                    4 => match definition(values) {
                        None => return self.refuse(),
                        defined => defined,
                    },
                    _ => return self.refuse(),
                }
            }
        };
        self.state = SixelState::Ground;
        let mut command = None;
        match byte {
            b'?'..=b'~' => {
                let bits = byte - b'?';
                command = Some(SixelCommand::Sixel { bits, count: 1 });
            }
            b'$' => command = Some(SixelCommand::Return),
            b'-' => command = Some(SixelCommand::NextBand),
            b'!' => self.state = SixelState::Repeat,
            b'"' => {
                self.state = SixelState::Raster {
                    index: 0,
                    size: [0; 2],
                };
            }
            b'#' => {
                self.state = SixelState::Colour {
                    index: 0,
                    values: [0; 4],
                };
            }
            _ => {}
        }
        SixelStep { record, command }
    }

    /// xterm's data error, at this byte: the record is over, without effect.
    fn refuse(&mut self) -> SixelStep {
        self.state = SixelState::Ground;
        SixelStep::default()
    }
}

/// A register's definition, `Pu;Px;Py;Pz`, where xterm carries it out: in
/// HLS (1) with a hue of at most 360 and the rest at most 100, or in RGB (2)
/// with all three at most 100.
fn definition([space, x, y, z]: [u32; 4]) -> Option<SixelRecord> {
    match space {
        1 if x <= 360 && y <= 100 && z <= 100 => Some(SixelRecord::Hls),
        2 if x <= 100 && y <= 100 && z <= 100 => Some(SixelRecord::Rgb([x, y, z])),
        _ => None,
    }
}

/// What the sixel stream says about the image's extent, measured a byte at
/// a time as the stream arrives — before, and whatever, the capture bound
/// keeps of it (#635).
///
/// Two facts, both of which describe the image and neither of which may
/// depend on how much of it a test chose to keep: what its raster attributes
/// (`"Pan;Pad;Ph;Pv`) declare, which is the payload's
/// [`size`](GraphicsPayload::size), and its height, which moves the cursor
/// past it. Both used to be read off the retained data, so a payload past
/// the bound lost its size and stopped moving the cursor. Fixed-size, so
/// measuring costs the same whatever the stream's length.
///
/// And one fact of the DCS header before the stream: its background select,
/// `P2`, which decides what a decode fills (#766). Read from the parameter
/// bytes as they arrive too, so a header of any length is read whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SixelMeter {
    parser: SixelParser,
    /// The larger of each side over the raster attributes so far: xterm
    /// takes them wherever they stand and never makes the image smaller.
    /// 0 for a side none has named.
    declared: (u32, u32),
    /// How far down the image goes so far.
    extent: SixelExtent,
    /// Which header parameter is arriving, counted by `;`: index 1 is `P2`.
    parameter: u8,
    /// Set by a byte other than a digit inside a parameter — a sub-parameter
    /// or a marker — after which nothing up to the next `;` is its number.
    past_number: bool,
    /// The background select, `P2`: 0 where the header leaves it out.
    background_select: u32,
}

impl SixelMeter {
    /// Measure all of `data`, a sixel stream after the `q` of its header.
    #[cfg(test)]
    pub(crate) fn over(data: &[u8]) -> Self {
        let mut meter = Self::default();
        for &byte in data {
            meter.feed(byte);
        }
        meter
    }

    /// Take one parameter byte of the DCS header, before the `q`. Only the
    /// background select is kept.
    pub(crate) fn header(&mut self, byte: u8) {
        match byte {
            b';' => {
                self.parameter = self.parameter.saturating_add(1);
                self.past_number = false;
            }
            b'0'..=b'9' if self.parameter == 1 && !self.past_number => {
                self.background_select = self
                    .background_select
                    .saturating_mul(10)
                    .saturating_add(u32::from(byte - b'0'));
            }
            b'0'..=b'9' => {}
            _ => self.past_number = true,
        }
    }

    /// The header's background select, `P2`: 0 where it leaves it out.
    pub(crate) fn background_select(&self) -> u32 {
        self.background_select
    }

    /// Take one byte of the stream.
    pub(crate) fn feed(&mut self, byte: u8) {
        let step = self.parser.feed(byte);
        let extent = &mut self.extent;
        if let Some(SixelRecord::Raster { width, height }) = step.record {
            self.declared.0 = self.declared.0.max(width);
            self.declared.1 = self.declared.1.max(height);
            extent.height = extent.height.max(height);
        }
        match step.command {
            // A sixel's bits are its band's rows, the lowest bit the top
            // one, and one with no bit set paints nothing.
            Some(SixelCommand::Sixel { bits, .. }) if bits != 0 => {
                let band = extent.feeds.saturating_mul(6);
                let lowest = band.saturating_add(bits.ilog2() + 1);
                extent.height = extent.height.max(lowest);
            }
            Some(SixelCommand::NextBand) => {
                extent.feeds = extent.feeds.saturating_add(1);
                extent.fed = extent.height.min(extent.feeds.saturating_mul(6));
            }
            _ => {}
        }
    }

    /// The size the raster attributes declare, if they declare both sides.
    pub(crate) fn declared(&self) -> Option<(u32, u32)> {
        let (width, height) = self.declared;
        (width > 0 && height > 0).then_some(self.declared)
    }
}

/// The image ids, first to last, whose images a kitty delete frees — as
/// kitty's `handle_delete_command` (`graphics.c`) frees them — or `None`
/// where that is not knowable here.
///
/// Only the upper-case deletes free an image with an id; the lower-case ones
/// remove its placements and keep it ("The uppercase variants will delete
/// the image data as well", the protocol's "Deleting images"). And only the
/// deletes by id are
/// decided by the escape alone, without `p=`: `d=I` frees the image with that
/// id, placed or not, and `d=R` every image whose id lies in `x=` to `y=`
/// (`id_range_filter_func`). Naming one placement (`p=`) frees the image
/// only if it was the last, and the deletes by position, number or frame
/// free what is placed there — facts about placements, which termlens does
/// not keep; `docs/LIMITATIONS.md` says so.
fn forgets(control: &KittyControl) -> Option<(u32, u32)> {
    let value = |key: u8| control.number(key).unwrap_or(0);
    if value(b'p') != 0 {
        return None;
    }
    match control.flag(b'd') {
        Some(b'I') => Some((value(b'i'), value(b'i'))).filter(|&(id, _)| id != 0),
        // An image without an id is in no range: kitty's filter asks for a
        // client id first.
        Some(b'R') => {
            Some((value(b'x').max(1), value(b'y'))).filter(|&(first, last)| first <= last)
        }
        _ => None,
    }
}

/// The cells a kitty placement covers, `(cols, rows)`, computed as kitty
/// computes them (`update_dest_rect` in kitty's `graphics.c`): `c=` and `r=`
/// when both are given; otherwise from the source rectangle — `w=`/`h=` or
/// the whole image, less `x=`/`y=` — and the cell size, keeping the image's
/// aspect when one of the two is given. `None` when that needs an image size
/// or a cell size nobody stated.
pub(crate) fn kitty_cells(
    placement: &Placement,
    image: Option<(u32, u32)>,
    cell: Option<(u16, u16)>,
) -> Option<(u32, u32)> {
    let (cols, rows) = (placement.cols, placement.rows);
    if cols > 0 && rows > 0 {
        return Some((cols, rows));
    }
    let (cell_w, cell_h) = cell
        .map(|(w, h)| (u64::from(w), u64::from(h)))
        .filter(|&(w, h)| w > 0 && h > 0)?;
    // Every number below is one the program under test chose, any of them
    // up to `u32::MAX`, so the arithmetic is done in `u64` — where none of
    // these sums and products of two `u32`s can overflow — and the result
    // saturates on the way back (#634). In `u32` a large `r=` panicked the
    // emulator in a debug build and moved the cursor by a wrapped amount in
    // a release one. kitty's own `update_dest_rect` computes in `uint32_t`,
    // but kitty refuses an image over 10000 pixels a side before it gets
    // there; termlens sizes a placement from what the escape declared, so
    // it cannot lean on that.
    let (image_w, image_h) = image.map(|(w, h)| (u64::from(w), u64::from(h)))?;
    let src_w = match u64::from(placement.src_width) {
        0 => image_w,
        width => width,
    };
    let src_h = match u64::from(placement.src_height) {
        0 => image_h,
        height => height,
    };
    let src_w = src_w.min(image_w - u64::from(placement.src_x).min(image_w));
    let src_h = src_h.min(image_h - u64::from(placement.src_y).min(image_h));
    let offset_x = u64::from(placement.cell_x).min(cell_w - 1);
    let offset_y = u64::from(placement.cell_y).min(cell_h - 1);
    let (given_cols, given_rows) = (u64::from(cols), u64::from(rows));
    let (auto_cols, auto_rows) = (cols == 0, rows == 0);
    let mut out_cols = given_cols;
    let mut out_rows = given_rows;
    // `f64` holds every integer below 2^53, and `cell * count + offset` stays
    // under 2^49; the cast back from `f64` saturates.
    #[allow(clippy::cast_precision_loss)]
    let float = |value: u64| value as f64;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ceil = |value: f64| value.ceil() as u64;
    if auto_cols {
        out_cols = if auto_rows {
            (src_w + offset_x).div_ceil(cell_w)
        } else if src_h == 0 {
            0
        } else {
            let height = float(cell_h * given_rows + offset_y);
            ceil(height * float(src_w) / float(src_h) / float(cell_w))
        };
    }
    if auto_rows {
        out_rows = if auto_cols {
            (src_h + offset_y).div_ceil(cell_h)
        } else if src_w == 0 {
            0
        } else {
            let width = float(cell_w * given_cols + offset_x);
            ceil(width * float(src_h) / float(src_w) / float(cell_h))
        };
    }
    let saturate = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    Some((saturate(out_cols), saturate(out_rows)))
}

/// A kitty control block (`a=T,i=3,f=32`), read once (#843), and only if
/// kitty would read it (#841).
///
/// Each key keeps the *last* value the block gave it: kitty's
/// `parse_graphics_code` (`kitty/parse-graphics-command.h`, 0.49.2) stores
/// every value into its field as it reads it (`U(x) case x: g.x = code`), so
/// a later one replaces an earlier one. Every reader used to search the
/// block for itself and stop at the first pair naming its key, and the query
/// test took any `a=q` at all, so a client that appended overrides to a set
/// of defaults got the defaults here and the overrides in kitty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KittyControl {
    /// The value of each key, by [`slot`]: a flag's byte, an unsigned
    /// integer, or a signed one's two's-complement bits.
    values: [Option<u32>; 52],
}

impl Default for KittyControl {
    fn default() -> Self {
        Self { values: [None; 52] }
    }
}

/// Where a key's value lives in [`KittyControl`]: kitty's keys are single
/// ASCII letters, lower case first.
fn slot(key: u8) -> Option<usize> {
    match key {
        b'a'..=b'z' => Some(usize::from(key - b'a')),
        b'A'..=b'Z' => Some(26 + usize::from(key - b'A')),
        _ => None,
    }
}

/// What kind of value a kitty key takes, from the `enum KEYS` of kitty's
/// `parse_graphics_code` (0.49.2); `None` for a byte that is no key there.
/// `e` (`report_supported`) is one from kitty 0.50 only, so a feature query
/// is refused here as 0.49 refuses it.
#[derive(Clone, Copy)]
enum KittyValue {
    /// One byte from the set kitty accepts for that key.
    Flag(&'static [u8]),
    /// 1 to 10 digits, within `u32`.
    Unsigned,
    /// The same, after an optional `-`.
    Signed,
}

fn kitty_value(key: u8) -> Option<KittyValue> {
    Some(match key {
        b'a' => KittyValue::Flag(b"Tacdfpqt"),
        b'd' => KittyValue::Flag(b"ACFINPQRXYZacfinpqrxyz"),
        b't' => KittyValue::Flag(b"dfst"),
        b'o' => KittyValue::Flag(b"z"),
        b'z' | b'H' | b'V' => KittyValue::Signed,
        b'f' | b'm' | b'i' | b'I' | b'p' | b'q' | b'w' | b'h' | b'x' | b'y' | b'v' | b's'
        | b'S' | b'O' | b'c' | b'r' | b'X' | b'Y' | b'C' | b'U' | b'P' | b'Q' | b'N' => {
            KittyValue::Unsigned
        }
        _ => return None,
    })
}

/// kitty's `READ_UINT`: up to ten digits, refused when there are none or
/// when they pass `UINT32_MAX`. An eleventh digit is left where it is, for
/// the separator test after it to refuse.
fn kitty_digits(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let count = bytes
        .iter()
        .take(10)
        .take_while(|b| b.is_ascii_digit())
        .count();
    if count == 0 {
        return None;
    }
    let value = bytes[..count]
        .iter()
        .fold(0u64, |value, &b| value * 10 + u64::from(b - b'0'));
    Some((u32::try_from(value).ok()?, &bytes[count..]))
}

impl KittyControl {
    /// Read the keys of a control block, the bytes after its `G` and
    /// before its `;`, as kitty's `parse_graphics_code` (0.49.2) reads
    /// them; `payload` says whether a `;` ended them.
    ///
    /// `None` where kitty refuses the escape: a byte that is no key
    /// (`REPORT_ERROR` at line 92 of `parse-graphics-command.h`), no `=`
    /// after it, a flag value outside its set (140), a value with no digits
    /// (159) or past `u32` (161), and anything but `,` or `;` after a value
    /// (190) — a `,` before the `;` included, since kitty then reads the `;`
    /// as a key. kitty's `REPORT_ERROR` only logs (`vt-parser.c:171`), and
    /// the command never reaches `screen_handle_graphics_command`: nothing
    /// is loaded, placed or answered (#841). Every such escape was read a
    /// key at a time, and went ahead.
    pub(crate) fn parse(keys: &[u8], payload: bool) -> Option<Self> {
        let mut control = Self::default();
        let mut rest = keys;
        // kitty's `if (parser_buf[pos] == ';') state = AFTER_VALUE`: a
        // block with no keys is fine, `;` or not. One that ends on a `,`
        // is too, unless a `;` follows it.
        let mut after_comma = false;
        while let [key, after @ ..] = rest {
            let [b'=', after @ ..] = after else {
                return None;
            };
            let (value, after) = match kitty_value(*key)? {
                KittyValue::Flag(set) => match after {
                    [value, after @ ..] if set.contains(value) => (u32::from(*value), after),
                    _ => return None,
                },
                KittyValue::Unsigned => kitty_digits(after)?,
                KittyValue::Signed => {
                    let (negative, after) = match after {
                        [b'-', after @ ..] => (true, after),
                        _ => (false, after),
                    };
                    let (code, after) = kitty_digits(after)?;
                    // `0 - (int32_t)code`, kept as its bits.
                    (if negative { code.wrapping_neg() } else { code }, after)
                }
            };
            control.values[slot(*key)?] = Some(value);
            match after {
                [] => {
                    after_comma = false;
                    rest = after;
                }
                [b',', after @ ..] => {
                    after_comma = true;
                    rest = after;
                }
                _ => return None,
            }
        }
        (!(after_comma && payload)).then_some(control)
    }

    /// The byte a flag key (`a`, `d`, `t`, `o`) was set to.
    pub(crate) fn flag(&self, key: u8) -> Option<u8> {
        self.values[slot(key)?].and_then(|value| u8::try_from(value).ok())
    }

    /// The value of an unsigned key, if the block gave it one.
    pub(crate) fn number(&self, key: u8) -> Option<u32> {
        self.values[slot(key)?]
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn kitty_payload(control: &[u8], data: &[u8]) -> GraphicsPayload {
        let mut builder = GraphicsBuilder::default();
        builder.kitty_keys(control);
        builder.chunk(data.len() as u64, data, true, usize::MAX);
        builder.finish().expect("a payload")
    }

    #[test]
    fn a_kitty_control_block_yields_every_fact_it_states() {
        let payload = kitty_payload(b"a=T,q=2,f=32,o=z,s=954,v=133,i=7,c=106,r=7", b"AAAA");
        assert_eq!(payload.protocol(), GraphicsProtocol::Kitty);
        assert_eq!(payload.action(), GraphicsAction::TransmitAndPlace);
        assert_eq!(payload.format(), GraphicsFormat::Rgba);
        assert!(payload.compressed());
        assert_eq!(payload.transmission(), None);
        assert_eq!(payload.id(), Some(7));
        assert_eq!(payload.size(), Some((954, 133)));
        assert_eq!(payload.cells(), Some((106, 7)));
        assert_eq!(payload.data(), Some(&b"AAAA"[..]));
    }

    /// kitty reads a `c=` or an `r=` that is missing as 0, and works that side
    /// out from the other. An image that named one side alone had no size in
    /// cells here, unless the other was written as 0 (#997).
    #[test]
    fn one_side_of_a_placement_is_reported_without_the_other() {
        for (control, cells, shown) in [
            (&b"a=T,c=4"[..], Some((4, 0)), " 4x?cells "),
            (b"a=p,i=1,c=4,r=0", Some((4, 0)), " 4x?cells "),
            (b"a=T,r=2", Some((0, 2)), " ?x2cells "),
            (b"a=t,i=1,c=0,r=2", Some((0, 2)), " ?x2cells "),
            (b"a=T,c=4,r=2", Some((4, 2)), " 4x2cells "),
            (b"a=T,c=70000", Some((u16::MAX, 0)), " 65535x?cells "),
            (b"a=T,i=1", None, ""),
            (b"a=T,c=0,r=0", None, ""),
            // Two frames of an animation, and not a size.
            (b"a=a,i=1,c=2", None, ""),
            (b"a=f,i=1,c=1,r=2", None, ""),
            (b"a=c,i=1,c=1,r=2", None, ""),
        ] {
            let payload = kitty_payload(control, b"");
            let control = String::from_utf8_lossy(control);
            assert_eq!(payload.cells(), cells, "{control}");
            let rendered = format!("{payload:?}");
            assert_eq!(rendered.contains("cells"), cells.is_some(), "{rendered}");
            assert!(rendered.contains(shown), "{control}: {rendered}");
        }
    }

    #[test]
    fn the_protocols_defaults_are_the_protocols_defaults() {
        // A transmission naming neither action nor format is `a=t,f=32`:
        // transmit only. It was reported as `a=T`, an image placed, which
        // kitty never shows (#588).
        let payload = kitty_payload(b"s=1,v=1", b"AAAA");
        assert_eq!(payload.action(), GraphicsAction::Transmit);
        assert_eq!(payload.format(), GraphicsFormat::Rgba);
        assert!(!payload.compressed());
    }

    /// The placement facts the cursor move needs, read off the control
    /// block of the first chunk (#588).
    #[test]
    fn a_kitty_placement_records_its_size_source_and_whether_it_moves() {
        let mut builder = GraphicsBuilder::default();
        builder.kitty_keys(b"a=T,f=24,s=8,v=4,c=3,w=6,h=2,x=1,y=1,X=4,Y=5,I=9");
        builder.chunk(4, b"AAAA", true, usize::MAX);
        let (_, placement) = builder.finish_placed().expect("a payload");
        assert_eq!(
            placement,
            Placement {
                cols: 3,
                rows: 0,
                src_width: 6,
                src_height: 2,
                src_x: 1,
                src_y: 1,
                cell_x: 4,
                cell_y: 5,
                moves: true,
                shows: true,
                sixel: SixelExtent::default(),
                forgets: None,
                number: 9,
            }
        );
        for control in [&b"a=T,C=1"[..], b"a=T,U=1", b"a=p,i=1,P=2"] {
            let mut builder = GraphicsBuilder::default();
            builder.kitty_keys(control);
            builder.chunk(0, b"", true, usize::MAX);
            let (_, placement) = builder.finish_placed().expect("a payload");
            assert!(!placement.moves, "{}", String::from_utf8_lossy(control));
        }
    }

    /// kitty decides by value: `P=0` names no parent and `U=0` no
    /// placeholder, so both move the cursor, while any nonzero `U=` makes
    /// the placement virtual (`handle_put_command`, #844).
    #[test]
    fn p_and_u_decide_the_cursor_move_by_value() {
        let moves = |control: &[u8]| {
            let mut builder = GraphicsBuilder::default();
            builder.kitty_keys(control);
            builder.chunk(0, b"", true, usize::MAX);
            builder.finish_placed().expect("a payload").1.moves
        };
        assert!(moves(b"a=T,c=3,r=2,P=0"));
        assert!(moves(b"a=T,c=3,r=2,U=0"));
        assert!(!moves(b"a=T,c=3,r=2,U=2"));
        assert!(!moves(b"a=T,c=3,r=2,P=1"));
    }

    /// What a delete frees, as kitty's `handle_delete_command` frees it:
    /// only the upper-case deletes by id say so on their own, and only
    /// without `p=` (#672). Every other escape forgets nothing.
    #[test]
    fn a_kitty_delete_says_which_images_it_frees() {
        let forgotten = |control: &[u8]| {
            let mut builder = GraphicsBuilder::default();
            builder.kitty_keys(control);
            builder.chunk(0, b"", true, usize::MAX);
            builder.finish_placed().expect("a payload").1.forgets
        };
        assert_eq!(forgotten(b"a=d,d=I,i=7"), Some((7, 7)));
        assert_eq!(
            forgotten(b"a=d,d=I,i=7,p=0"),
            Some((7, 7)),
            "p=0 is no placement"
        );
        assert_eq!(forgotten(b"a=d,d=R,x=3,y=9"), Some((3, 9)));
        assert_eq!(forgotten(b"a=d,d=R,y=9"), Some((1, 9)), "no image has id 0");
        for keeps in [
            &b"a=d,d=i,i=7"[..],
            b"a=d,d=r,x=3,y=9",
            b"a=d,d=I,i=7,p=2",
            b"a=d,d=R,x=3,y=9,p=2",
            b"a=d,d=R,x=9,y=3",
            b"a=d,d=I",
            b"a=d",
            b"a=d,d=A",
            b"a=d,d=N,I=7",
            b"a=d,d=C",
            b"a=d,d=Z,z=-1",
            b"a=t,d=I,i=7",
            b"a=p,d=I,i=7",
        ] {
            assert_eq!(forgotten(keeps), None, "{}", String::from_utf8_lossy(keeps));
        }
    }

    /// kitty's own arithmetic (`update_dest_rect`): the cells given, or the
    /// source rectangle over the cell size, rounded up, keeping the aspect
    /// when only one side is given.
    #[test]
    fn kitty_sizes_a_placement_as_kitty_does() {
        let cell = Some((10, 20));
        let given = |cols, rows| Placement {
            cols,
            rows,
            ..Placement::default()
        };
        // Both given: no image or cell size needed.
        assert_eq!(kitty_cells(&given(3, 2), None, None), Some((3, 2)));
        // Neither: the image over the cell, rounded up.
        assert_eq!(
            kitty_cells(&given(0, 0), Some((25, 41)), cell),
            Some((3, 3))
        );
        // One given: the other keeps the aspect. 2 rows are 40 px tall, so a
        // 20x10 image is 80 px wide there: 8 columns.
        assert_eq!(
            kitty_cells(&given(0, 2), Some((20, 10)), cell),
            Some((8, 2))
        );
        assert_eq!(
            kitty_cells(&given(4, 0), Some((20, 10)), cell),
            Some((4, 1))
        );
        // A source rectangle, less its origin, and the offset in the cell.
        let cropped = Placement {
            src_width: 15,
            src_height: 50,
            src_x: 10,
            cell_x: 6,
            ..given(0, 0)
        };
        // 15 wide but only 10 left past x=10; plus 6: 16 px, 2 columns.
        assert_eq!(kitty_cells(&cropped, Some((20, 60)), cell), Some((2, 3)));
        // Nothing to compute from: no move rather than a guess.
        assert_eq!(kitty_cells(&given(0, 0), None, cell), None);
        assert_eq!(kitty_cells(&given(0, 0), Some((20, 10)), None), None);
    }

    /// Every key is a number the program under test chose, `u32::MAX`
    /// included: the cells saturate rather than overflow (#634). Each of
    /// these panicked in a debug build and wrapped in a release one.
    #[test]
    fn kitty_sizes_a_placement_of_any_size_without_overflowing() {
        let cell = Some((10, 20));
        let image = Some((1, 1));
        let max = u32::MAX;
        let given = |placement: Placement| kitty_cells(&placement, image, cell);
        // `c=` alone: 10 * MAX px wide keeps a 1:1 aspect, MAX / 2 rows.
        assert_eq!(
            given(Placement {
                cols: max,
                ..Placement::default()
            }),
            Some((max, max / 2 + 1))
        );
        // `r=` alone: 20 * MAX px tall is 2 * MAX columns, saturated.
        assert_eq!(
            given(Placement {
                rows: max,
                ..Placement::default()
            }),
            Some((max, max))
        );
        // `s=` with an offset in the cell: (MAX + 5) / 10, rounded up.
        assert_eq!(
            kitty_cells(
                &Placement {
                    cell_x: 5,
                    ..Placement::default()
                },
                Some((max, 1)),
                cell
            ),
            Some((429_496_730, 1))
        );
        // `v=` likewise: (MAX + 7) / 20, rounded up.
        assert_eq!(
            kitty_cells(
                &Placement {
                    cell_y: 7,
                    ..Placement::default()
                },
                Some((1, max)),
                cell
            ),
            Some((1, 214_748_366))
        );
    }

    /// xterm takes raster attributes wherever they stand and grows the image
    /// to them, so a payload's size is the larger of each side over all of
    /// them, an empty or zero side being 1 (#961). They take effect at the
    /// byte after them, so ones that end the stream declare nothing.
    #[test]
    fn a_sixel_meter_takes_the_larger_side_of_every_raster_record() {
        for (data, declared) in [
            (&b"\"1;1;18;12#0~"[..], Some((18, 12))),
            (b"#0;2;0;0;0\"1;1;4;6~", Some((4, 6))),
            // After a sixel, and more than one.
            (b"~\"1;1;4;6~", Some((4, 6))),
            (b"\"1;1;3;30\"1;1;5;14@", Some((5, 30))),
            // A side given as 0, or left empty.
            (b"\"1;1;0;6~", Some((1, 6))),
            (b"\"1;1;;6~", Some((1, 6))),
            (b"\"1;1;4;~", Some((4, 1))),
            // One side alone is no size.
            (b"\"1;1;4~", None),
            (b"\"1;1~", None),
            (b"#0~~", None),
            // Cut off by the end of the stream.
            (b"\"1;1;4;6", None),
            // A fifth parameter is ignored. A sixth is an error to xterm,
            // and the record has no effect.
            (b"\"1;1;4;6;9~", Some((4, 6))),
            (b"\"1;1;4;6;9;9~", None),
            // Huge numbers saturate rather than overflow.
            (b"\"1;1;99999999999;6~", Some((u32::MAX, 6))),
        ] {
            let shown = String::from_utf8_lossy(data);
            assert_eq!(SixelMeter::over(data).declared(), declared, "{shown}");
        }
    }

    /// Padding ends a chunk, so it may close any four-byte quantum of the
    /// joined body (#637) — and nowhere else.
    #[cfg(feature = "decode")]
    #[test]
    fn chunked_base64_takes_padding_at_a_quantum_boundary_only() {
        assert_eq!(decode_chunked_base64(b"/w==AAA="), Some(vec![0xff, 0, 0]));
        assert_eq!(decode_chunked_base64(b"/w==AA=="), Some(vec![0xff, 0]));
        assert_eq!(
            decode_chunked_base64(b"AAAA/w=="),
            Some(vec![0, 0, 0, 0xff])
        );
        assert_eq!(decode_chunked_base64(b""), Some(vec![]));
        // An unpadded short tail, as before.
        assert_eq!(decode_chunked_base64(b"AAAA/w"), Some(vec![0, 0, 0, 0xff]));
        for bad in [&b"/w=A"[..], b"A===", b"/w==A", b"/w=", b"AA=AAAAA"] {
            assert_eq!(
                decode_chunked_base64(bad),
                None,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    /// xterm keeps what a sixel paints past its declared size: its decoder
    /// takes the larger of the declared and the painted extent on each axis
    /// (`graphics_sixel.c`, the raster branch and `set_sixel`) (#638). It
    /// was cropped to the declared 2x6.
    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_painting_past_its_declared_size_keeps_what_it_painted() {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(
            40,
            b"\"1;1;2;6#0;2;100;0;0~~~~~~~~-~~~~~~~~",
            true,
            usize::MAX,
        );
        let payload = builder.finish().expect("a payload");
        assert_eq!(payload.size(), Some((2, 6)), "still the declared size");
        let bitmap = payload.decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (8, 12));
        assert_eq!(bitmap.pixel(5, 0), Some([255, 0, 0, 255]));
        assert_eq!(bitmap.pixel(0, 8), Some([255, 0, 0, 255]));
        // A declared size larger than the painting is kept, as before, the
        // unpainted rest of it the background the default header fills in
        // register 0, red here (#766); and painting that only advances the
        // cursor (`?` sets no pixel) grows nothing.
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(30, b"\"1;1;4;12#0;2;100;0;0~~????", true, usize::MAX);
        let bitmap = builder
            .finish()
            .expect("a payload")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (4, 12));
        assert_eq!(bitmap.pixel(3, 11), Some([255, 0, 0, 255]));
        // Nor does moving on past the cap: only painting there is refused.
        let bitmap = sixel_payload(b"#1~!4294967295?$~").decode();
        assert_eq!(bitmap.expect("decodes").width(), 1);
        assert!(matches!(
            sixel_payload(b"#1~!4096?~").decode(),
            Err(DecodeError::TooLarge(_))
        ));
        // Still under the cap: a painting past 4096 is refused as before.
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(30, b"\"1;1;2;6#0;2;100;0;0!4097~", true, usize::MAX);
        assert!(matches!(
            builder.finish().expect("a payload").decode(),
            Err(DecodeError::TooLarge(_))
        ));
    }

    /// xterm measures a sixel down to its lowest painted pixel; each sixel
    /// character's bits are its band's six rows, the low bit the top one.
    #[test]
    fn a_sixel_is_as_tall_as_the_lowest_pixel_it_paints() {
        assert_eq!(SixelMeter::over(b"#0~~~~").extent.height, 6);
        assert_eq!(SixelMeter::over(b"#0~-~-@").extent.height, 13);
        // `?` paints nothing; colour and raster parameters are not sixels.
        assert_eq!(SixelMeter::over(b"#0;2;100;0;0??-??").extent.height, 0);
        // As tall as the raster attributes say, where they say more.
        assert_eq!(
            SixelMeter::over(b"\"1;1;4;45#0;2;100;0;0??").extent.height,
            45
        );
        assert_eq!(SixelMeter::over(b"\"1;1;4;3#0~-@").extent.height, 7);
        // Measured from the data as it arrives, so past the capture bound
        // too.
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(8, b"\"1;1;4;45#0~-~", true, 0);
        let (payload, placement) = builder.finish_placed().expect("a payload");
        assert_eq!(payload.data(), None, "dropped by the bound");
        assert_eq!(placement.sixel.height, 45);
    }

    /// The byte that ends a colour definition xterm refuses is dropped, so
    /// the height that moves the cursor is the decoded image's: a dropped
    /// `-` ends no band and a dropped sixel paints no row.
    #[cfg(feature = "decode")]
    #[test]
    fn a_byte_a_refused_colour_definition_drops_is_not_measured() {
        for (data, height) in [
            (&b"#1;2;150;0;0-~"[..], 6),
            (b"#1;2;100;0;0-~", 12),
            (b"~-#1;2;0;0;100;7~", 6),
            (b"~-#1;2;0;0;100~", 12),
            (b"~-#1;2;0;0;100#2~", 12),
        ] {
            assert_eq!(
                SixelMeter::over(data).extent.height,
                height,
                "{}",
                String::from_utf8_lossy(data)
            );
            let decoded = sixel_payload(data).decode().expect("decodes");
            assert_eq!(
                decoded.height(),
                height,
                "{}",
                String::from_utf8_lossy(data)
            );
        }
    }

    #[test]
    fn a_delete_is_not_an_image() {
        let payload = kitty_payload(b"a=d,d=I,i=1,q=2", b"");
        assert_eq!(payload.action(), GraphicsAction::Delete);
        assert!(!payload.action().carries_image());
    }

    /// kitty 0.49's flag sets, its signed keys and the value bounds, read
    /// as its `parse_graphics_code` reads them (#841); and a key given
    /// twice keeps its last value (#843).
    #[test]
    fn a_kitty_control_block_is_read_as_kittys_parser_reads_it() {
        let parse = |keys: &[u8]| KittyControl::parse(keys, true);
        for (key, set) in [
            (b'a', &b"Tacdfpqt"[..]),
            (b'd', b"ACFINPQRXYZacfinpqrxyz"),
            (b't', b"dfst"),
            (b'o', b"z"),
        ] {
            for value in 0x21..0x7f_u8 {
                let keys = [key, b'=', value];
                let read = parse(&keys).and_then(|control| control.flag(key));
                let expected = set.contains(&value).then_some(value);
                assert_eq!(read, expected, "{}", String::from_utf8_lossy(&keys));
            }
        }
        let control = parse(b"z=-1,H=-2147483648,V=7,i=1,i=4294967295").unwrap();
        assert_eq!(control.number(b'z'), Some(u32::MAX), "-1 kept as its bits");
        assert_eq!(control.number(b'H'), Some(1 << 31));
        assert_eq!(control.number(b'V'), Some(7));
        assert_eq!(control.number(b'i'), Some(u32::MAX), "the last of two");
        // Every key of 0.49, and none besides.
        let keys = b"adtofmiIpqwhxyvsSOcrXYzCUPQNHV";
        for key in (b'A'..=b'Z').chain(b'a'..=b'z') {
            let value: &[u8] = match key {
                b'a' => b"T",
                b'd' => b"a",
                b't' => b"d",
                b'o' => b"z",
                _ => b"1",
            };
            let block = [&[key, b'='][..], value].concat();
            assert_eq!(
                parse(&block).is_some(),
                keys.contains(&key),
                "{}",
                key as char
            );
        }
        // The end of the block: a `,` is accepted only when no `;` follows.
        assert!(KittyControl::parse(b"a=d,", false).is_some());
        assert!(KittyControl::parse(b"a=d,", true).is_none());
        assert!(KittyControl::parse(b"", true).is_some());
        assert!(KittyControl::parse(b"a=", false).is_none());
        assert!(KittyControl::parse(b"i", false).is_none());
    }

    /// An action termlens does not classify, here `a=a` (animate), is not
    /// guessed to carry an image. One kitty does not know at all, such as
    /// `a=z`, is no command (#841).
    #[test]
    fn an_unknown_action_is_not_guessed_to_carry_one() {
        let payload = kitty_payload(b"a=a,i=1", b"");
        assert_eq!(payload.action(), GraphicsAction::Other);
        assert!(!payload.action().carries_image());
    }

    #[test]
    fn chunks_join_into_one_payload() {
        let mut builder = GraphicsBuilder::default();
        builder.kitty_keys(b"a=T,f=32,s=2,v=1,m=1");
        builder.chunk(20, b"AAAA", true, usize::MAX);
        builder.chunk(10, b"BBBB", true, usize::MAX);
        let payload = builder.finish().expect("a payload");
        assert_eq!(payload.chunks(), 2);
        assert_eq!(payload.bytes(), 30);
        assert_eq!(payload.data(), Some(&b"AAAABBBB"[..]));
    }

    #[test]
    fn a_payload_past_the_bound_is_counted_and_not_kept() {
        let mut builder = GraphicsBuilder::default();
        builder.kitty_keys(b"a=T,f=32,s=2,v=1");
        builder.chunk(64, b"AAAABBBB", false, usize::MAX);
        let payload = builder.finish().expect("a payload");
        assert_eq!(payload.bytes(), 64, "the cost is still known");
        assert_eq!(payload.data(), None, "and the bytes are not kept");
    }

    #[test]
    fn a_sixel_reads_its_size_off_its_raster_attributes() {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(30, b"\"1;1;18;12#0;2;100;100;100~", true, usize::MAX);
        let payload = builder.finish().expect("a payload");
        assert_eq!(payload.protocol(), GraphicsProtocol::Sixel);
        assert_eq!(payload.size(), Some((18, 12)));
        assert_eq!(payload.format(), GraphicsFormat::Sixel);
    }

    #[test]
    fn a_sixel_that_declares_no_size_says_so_rather_than_guessing() {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(10, b"#0;2;100;100;100~~~", true, usize::MAX);
        assert_eq!(builder.finish().expect("a payload").size(), None);
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_kitty_rgba_transmission_decodes_to_its_pixels() {
        // Two pixels: opaque red, half-transparent blue.
        let raw = [0xff, 0x00, 0x00, 0xff, 0x00, 0x00, 0xff, 0x80];
        let data = base64(&raw);
        let payload = kitty_payload(b"a=T,f=32,s=2,v=1", data.as_bytes());
        let bitmap = payload.decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (2, 1));
        assert_eq!(bitmap.pixel(0, 0), Some([0xff, 0, 0, 0xff]));
        assert_eq!(bitmap.pixel(1, 0), Some([0, 0, 0xff, 0x80]));
        assert_eq!(bitmap.pixel(2, 0), None, "out of bounds is None");
    }

    #[cfg(feature = "decode")]
    #[test]
    fn an_rgb_transmission_is_opaque() {
        let data = base64(&[0x11, 0x22, 0x33]);
        let payload = kitty_payload(b"a=T,f=24,s=1,v=1", data.as_bytes());
        let bitmap = payload.decode().expect("decodes");
        assert_eq!(bitmap.pixel(0, 0), Some([0x11, 0x22, 0x33, 0xff]));
    }

    #[cfg(feature = "decode")]
    fn sixel_payload(data: &[u8]) -> GraphicsPayload {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(data.len() as u64, data, true, usize::MAX);
        builder.finish().expect("a payload")
    }

    /// A sixel whose DCS header carried `head`, the parameter bytes before
    /// its `q`, as the tracker hands them to the meter.
    #[cfg(feature = "decode")]
    fn sixel_under_header(head: &[u8], data: &[u8]) -> GraphicsPayload {
        let mut meter = SixelMeter::default();
        head.iter().for_each(|&byte| meter.header(byte));
        data.iter().for_each(|&byte| meter.feed(byte));
        let mut builder = GraphicsBuilder::default();
        builder.sixel(&meter);
        builder.chunk(data.len() as u64, data, true, usize::MAX);
        builder.finish().expect("a payload")
    }

    /// Every size in a payload is chosen by the program under test, and each
    /// of these turns a handful of bytes into a request for gigabytes if it
    /// is trusted. All five were live before the ceiling went in.
    ///
    /// One table on purpose, so a sixth path cannot appear without a line
    /// here saying what bounds it.
    #[cfg(feature = "decode")]
    #[test]
    fn a_payload_cannot_choose_how_much_memory_a_decode_spends() {
        // A declared size no terminal could place, refused before any data
        // is read.
        assert!(
            matches!(
                kitty_payload(b"a=T,f=32,s=65535,v=65535", b"AAAA").decode(),
                Err(DecodeError::TooLarge(_))
            ),
            "a 65535x65535 kitty transmission was not refused"
        );

        // A zlib bomb: four declared bytes, four mebibytes inside. The
        // inflate is bounded by the declared size, so it never expands.
        let bomb = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0u8; 4 << 20], 9);
        assert!(bomb.len() < 64 << 10, "the fixture is meant to be small");
        assert!(
            matches!(
                kitty_payload(b"a=T,f=32,o=z,s=1,v=1", base64(&bomb).as_bytes()).decode(),
                Err(DecodeError::Malformed(_))
            ),
            "a payload inflating past its declared size was not refused"
        );

        // A sixel naming a colour register far past any palette.
        assert!(
            matches!(
                sixel_payload(b"#4000000000;2;100;100;100~").decode(),
                Err(DecodeError::TooLarge(_))
            ),
            "a four-billion colour register was not refused"
        );

        // A sixel repeat count. Twelve bytes of input.
        assert!(
            matches!(
                sixel_payload(b"#0;2;100;100;100!4294967295~").decode(),
                Err(DecodeError::TooLarge(_))
            ),
            "a four-billion repeat was not refused"
        );

        // Raster attributes, which reach the final allocation without the
        // pixel data being touched at all.
        assert!(
            matches!(
                sixel_payload(b"\"1;1;65535;65535#0;2;100;100;100~").decode(),
                Err(DecodeError::TooLarge(_))
            ),
            "a 65535x65535 declared sixel was not refused"
        );
    }

    /// The ceiling must not refuse anything real: a terminal-sized image in
    /// either protocol decodes exactly as before.
    #[cfg(feature = "decode")]
    #[test]
    fn an_ordinary_image_is_untouched_by_the_ceiling() {
        let raw = vec![0x40u8; 64 * 32 * 4];
        let bitmap = kitty_payload(b"a=T,f=32,s=64,v=32", base64(&raw).as_bytes())
            .decode()
            .expect("a 64x32 image still decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (64, 32));
        assert_eq!(bitmap.pixel(63, 31), Some([0x40, 0x40, 0x40, 0x40]));

        let sixel = sixel_payload(b"\"1;1;4;6#0;2;100;0;0~~~~")
            .decode()
            .expect("a small sixel still decodes");
        assert_eq!((sixel.width(), sixel.height()), (4, 6));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_compressed_transmission_is_inflated_first() {
        let raw = vec![0x40u8; 4 * 16 * 16];
        let data = base64(&miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
        let payload = kitty_payload(b"a=T,f=32,o=z,s=16,v=16", data.as_bytes());
        let bitmap = payload.decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (16, 16));
        assert_eq!(bitmap.pixel(15, 15), Some([0x40, 0x40, 0x40, 0x40]));
    }

    /// A declared dimension of zero contradicts the protocol — `s=` and `v=`
    /// are the pixel dimensions of a picture — so it is a refusal with a
    /// reason, never an `Ok` of an empty bitmap that reads as "the image was
    /// empty" (#404). Sixel already declines this by falling back to the
    /// painted extent.
    #[cfg(feature = "decode")]
    #[test]
    fn kitty_zero_dimensions_are_malformed() {
        for control in [
            b"a=T,f=32,s=0,v=0".as_slice(),
            b"a=T,f=32,s=8,v=0".as_slice(),
            b"a=T,f=32,s=0,v=8".as_slice(),
        ] {
            assert!(
                matches!(
                    kitty_payload(control, b"").decode(),
                    Err(DecodeError::Malformed(
                        "a kitty transmission declaring a zero dimension"
                    ))
                ),
                "a kitty transmission with a zero dimension was accepted: {}",
                String::from_utf8_lossy(control)
            );
        }
    }

    /// kitty loads a raw image (`f=24` or `f=32`, no `o=z`) into a buffer of
    /// the declared size plus 10 bytes (`initialize_load_data`,
    /// `graphics.c`) and aborts a load that outgrows it with `EFBIG`, "Too
    /// much data" (`load_image_data`). Within the buffer the surplus is
    /// never read: raw data leaves `data_sz` at the declared size, so
    /// `handle_add_command`'s `data_sz != required_sz` cannot fire, and the
    /// image is the declared prefix. #767 refused every surplus byte, and
    /// so refused what kitty draws: two RGBA pixels sent as `f=24`, the
    /// RGB/RGBA mix-up, which kitty shows as two pixels, the second
    /// magenta. The buffer fills chunk by chunk, so the surplus is the
    /// whole upload's, and a chunked one is held to the same 10 bytes.
    #[cfg(feature = "decode")]
    #[test]
    fn kitty_raw_data_may_run_ten_bytes_past_the_declared_size() {
        for (format, channels) in [(24, 3), (32, 4)] {
            let control = format!("a=T,f={format},s=2,v=1");
            let wanted = 2 * channels;
            for surplus in [0, 1, 10, 11] {
                let raw: Vec<u8> = (1..=u8::try_from(wanted + surplus).unwrap()).collect();
                let whole = kitty_payload(control.as_bytes(), base64(&raw).as_bytes());
                // `m=1` with the first pixel's bytes, then `m=0` with the
                // rest, each chunk its own base64, fed as the tracker feeds
                // the two escapes.
                let mut builder = GraphicsBuilder::default();
                builder.kitty_keys(format!("{control},m=1").as_bytes());
                let first = base64(&raw[..channels]);
                builder.chunk(first.len() as u64, first.as_bytes(), true, usize::MAX);
                builder.kitty_keys(b"m=0");
                let rest = base64(&raw[channels..]);
                builder.chunk(rest.len() as u64, rest.as_bytes(), true, usize::MAX);
                let chunked = builder.finish().expect("a payload");
                assert_eq!(chunked.chunks(), 2);
                for (shape, payload) in [("whole", whole), ("chunked", chunked)] {
                    let decoded = payload.decode();
                    if surplus <= 10 {
                        let bitmap = decoded.unwrap_or_else(|e| {
                            panic!("f={format}, {surplus} surplus bytes, {shape}: {e}")
                        });
                        assert_eq!((bitmap.width(), bitmap.height()), (2, 1));
                        // Two pixels and no more: the surplus is not read.
                        let pixels: u32 = bitmap.colours().iter().map(|(_, n)| n).sum();
                        assert_eq!(pixels, 2, "f={format}, {surplus} surplus bytes, {shape}");
                        // The second pixel is the declared prefix's.
                        let second = &raw[channels..2 * channels];
                        let alpha = if channels == 4 { second[3] } else { 0xff };
                        assert_eq!(
                            bitmap.pixel(1, 0),
                            Some([second[0], second[1], second[2], alpha]),
                            "f={format}, {surplus} surplus bytes, {shape}"
                        );
                    } else {
                        assert_eq!(
                            decoded,
                            Err(DecodeError::Malformed(
                                "raw data more than the 10 bytes past its declared size \
                                 that kitty loads (\"Too much data\")"
                            )),
                            "f={format}, {surplus} surplus bytes, {shape}"
                        );
                    }
                }
            }
        }
        // The CHANGELOG's mix-up, as kitty draws it: red, then magenta.
        let rgba = [0xff, 0, 0, 0xff, 0, 0xff, 0, 0xff];
        let mixed = kitty_payload(b"a=T,f=24,s=2,v=1", base64(&rgba).as_bytes());
        let bitmap = mixed.decode().expect("8 bytes for 6 is within kitty's 10");
        assert_eq!(bitmap.pixel(1, 0), Some([0xff, 0, 0xff, 0xff]));
        // Short is refused at once, as kitty's "Insufficient image data".
        let short = kitty_payload(b"a=T,f=32,s=2,v=1", base64(&rgba[..7]).as_bytes());
        assert_eq!(
            short.decode(),
            Err(DecodeError::Malformed(
                "fewer bytes than the declared size needs"
            ))
        );
    }

    /// Compressed, kitty inflates into exactly the declared size
    /// (`inflate_zlib`, `graphics.c`): more output than that is "Failed to
    /// inflate image data" (`Z_BUF_ERROR`), less is "Image data size post
    /// inflation does not match expected size". There is no slack after
    /// the inflate, so a zlib payload that inflates to the RGB/RGBA mix-up,
    /// or short of the size, is refused, and one that inflates to exactly
    /// the size decodes.
    #[cfg(feature = "decode")]
    #[test]
    fn kitty_zlib_data_must_inflate_to_exactly_the_declared_size() {
        // Red, then green, as RGBA: 8 bytes.
        let rgba = [0xff, 0, 0, 0xff, 0, 0xff, 0, 0xff];
        for (control, raw, decodes) in [
            ("a=T,f=24,s=2,v=1,o=z", &rgba[..], false),
            ("a=T,f=32,s=1,v=1,o=z", &rgba[..], false),
            ("a=T,f=32,s=2,v=1,o=z", &rgba[..7], false),
            ("a=T,f=32,s=2,v=1,o=z", &rgba[..], true),
        ] {
            let deflated = miniz_oxide::deflate::compress_to_vec_zlib(raw, 6);
            let payload = kitty_payload(control.as_bytes(), base64(&deflated).as_bytes());
            match payload.decode() {
                Ok(bitmap) if decodes => {
                    assert_eq!(bitmap.pixel(1, 0), Some([0, 0xff, 0, 0xff]));
                }
                Err(DecodeError::Malformed(_)) if !decodes => {}
                other => panic!("{control} inflating to {} bytes: {other:?}", raw.len()),
            }
        }
    }

    /// kitty loads compressed data into a buffer of the declared size plus
    /// 1024 bytes (`initialize_load_data`, `graphics.c`) and aborts a load
    /// that outgrows it with `EFBIG`, "Too much data" (`load_image_data`),
    /// before it inflates anything. termlens checked only what the data
    /// inflated to, so a padded stream that inflates to the declared size
    /// decoded where kitty refuses it (#810). Padded two ways: with empty
    /// stored blocks, which keep it one zlib stream that inflates to the
    /// image, and with bytes after its end, which zlib's inflate leaves
    /// unread. Whole and chunked, since kitty's buffer fills chunk by chunk.
    #[cfg(feature = "decode")]
    #[test]
    fn kitty_zlib_data_may_run_1024_bytes_past_the_declared_size() {
        // Red, then green, as RGBA: 8 bytes declared.
        let rgba = [0xff, 0, 0, 0xff, 0, 0xff, 0, 0xff];
        let control = "a=T,f=32,s=2,v=1,o=z";
        let limit = rgba.len() + 1024;
        let deflated = miniz_oxide::deflate::compress_to_vec_zlib(&rgba, 6);
        // Each a non-final stored block of no bytes, after the two-byte
        // header, where the deflate stream starts on a byte boundary.
        let stored = |blocks: usize| {
            let mut zlib = deflated[..2].to_vec();
            for _ in 0..blocks {
                zlib.extend_from_slice(&[0, 0, 0, 0xff, 0xff]);
            }
            zlib.extend_from_slice(&deflated[2..]);
            zlib
        };
        let trailing = |len: usize| {
            let mut zlib = deflated.clone();
            zlib.resize(len, 0);
            zlib
        };
        let fits = (limit - deflated.len()) / 5;
        for (padding, zlib, decodes) in [
            ("trailing bytes", trailing(limit), true),
            ("trailing bytes", trailing(limit + 1), false),
            ("empty stored blocks", stored(fits), true),
            ("empty stored blocks", stored(fits + 1), false),
        ] {
            let size = zlib.len();
            assert_eq!(size <= limit, decodes, "{padding}: {size} bytes");
            let whole = kitty_payload(control.as_bytes(), base64(&zlib).as_bytes());
            let mut builder = GraphicsBuilder::default();
            builder.kitty_keys(format!("{control},m=1").as_bytes());
            let first = base64(&zlib[..size / 2]);
            builder.chunk(first.len() as u64, first.as_bytes(), true, usize::MAX);
            builder.kitty_keys(b"m=0");
            let rest = base64(&zlib[size / 2..]);
            builder.chunk(rest.len() as u64, rest.as_bytes(), true, usize::MAX);
            let chunked = builder.finish().expect("a payload");
            assert_eq!(chunked.chunks(), 2);
            for (shape, payload) in [("whole", whole), ("chunked", chunked)] {
                let at = format!("{padding}, {size} bytes, {shape}");
                match payload.decode() {
                    Ok(bitmap) if decodes => {
                        assert_eq!(bitmap.pixel(1, 0), Some([0, 0xff, 0, 0xff]), "{at}");
                    }
                    Err(DecodeError::Malformed(reason)) if !decodes => assert_eq!(
                        reason,
                        "zlib data more than the 1024 bytes past its declared size that \
                         kitty loads (\"Too much data\")",
                        "{at}"
                    ),
                    other => panic!("{at}: {other:?}"),
                }
            }
        }
    }

    #[cfg(feature = "decode")]
    #[test]
    fn non_direct_kitty_transmissions_are_not_decoded_as_pixels() {
        let data = base64(&[1, 2, 3, 4]);
        for medium in *b"fts" {
            let control = format!("a=T,t={},f=32,s=1,v=1", char::from(medium));
            let payload = kitty_payload(control.as_bytes(), data.as_bytes());
            assert_eq!(
                payload.transmission(),
                Some(GraphicsTransmission::from_code(medium))
            );
            assert!(matches!(payload.decode(), Err(DecodeError::Unsupported(_))));
        }

        let direct = kitty_payload(b"a=T,t=d,f=32,s=1,v=1", data.as_bytes());
        assert_eq!(direct.transmission(), Some(GraphicsTransmission::Direct));
        assert_eq!(
            direct.decode().expect("direct data decodes").pixel(0, 0),
            Some([1, 2, 3, 4])
        );
    }

    #[cfg(feature = "decode")]
    #[test]
    fn every_refusal_names_its_reason() {
        let png = kitty_payload(b"a=T,f=100,s=1,v=1", b"AAAA");
        assert!(matches!(png.decode(), Err(DecodeError::Unsupported(_))));

        let delete = kitty_payload(b"a=d,i=1", b"");
        assert!(matches!(
            delete.decode(),
            Err(DecodeError::NoImage(GraphicsAction::Delete))
        ));

        let short = kitty_payload(b"a=T,f=32,s=64,v=64", b"AAAA");
        assert!(matches!(short.decode(), Err(DecodeError::Malformed(_))));

        let sizeless = kitty_payload(b"a=T,f=32", b"AAAA");
        assert!(matches!(sizeless.decode(), Err(DecodeError::Malformed(_))));

        let mut builder = GraphicsBuilder::default();
        builder.kitty_keys(b"a=T,f=32,s=2,v=1");
        builder.chunk(64, b"AAAABBBB", false, usize::MAX);
        let dropped = builder.finish().expect("a payload");
        assert_eq!(dropped.decode(), Err(DecodeError::NotCaptured));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_decodes_into_the_pixels_it_paints() {
        // A 4x6 image: register 0 is white, and `~` sets all six rows of the
        // band, so a run of four fills the whole thing.
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(40, b"\"1;1;4;6#0;2;100;100;100!4~-", true, usize::MAX);
        let bitmap = builder
            .finish()
            .expect("a payload")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (4, 6));
        for y in 0..6 {
            for x in 0..4 {
                assert_eq!(bitmap.pixel(x, y), Some([255, 255, 255, 255]), "({x},{y})");
            }
        }
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_pixel_nothing_painted_is_transparent_rather_than_black() {
        // `@` sets only the top row of the band; the five below it were
        // never written, and sixel has no alpha to say so with. Under a
        // header that selects no background (`P2 = 1`): the default one
        // fills them with register 0 (#766).
        let bitmap = sixel_under_header(b"0;1;0", b"\"1;1;1;6#0;2;0;100;0@-")
            .decode()
            .expect("decodes");
        assert_eq!(bitmap.pixel(0, 0), Some([0, 255, 0, 255]));
        assert_eq!(bitmap.pixel(0, 1), Some([0, 0, 0, 0]));
    }

    /// The default header's background fills the area the raster attributes
    /// have declared by the first sixel and nothing else, as xterm's
    /// `init_sixel_background` and Windows Terminal's
    /// `_fillImageBackground` fill it when that sixel arrives (#766): a
    /// sixel painted past the area is not filled around, and raster
    /// attributes after the first sixel grow the image and fill nothing.
    /// Both fill with the register itself and draw it through the palette,
    /// so the colour is register 0's as the image leaves it. Raster
    /// attributes with no sixel at all are filled, as Windows Terminal fills
    /// them at the terminator.
    #[cfg(feature = "decode")]
    #[test]
    fn the_default_background_fills_the_declared_area_in_register_0() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        const CLEAR: [u8; 4] = [0, 0, 0, 0];
        // 2x6 declared. `@` paints the top pixel of column 0, a run on
        // column 4 paints past the area, and register 0 is blue at the end.
        let bitmap = sixel_payload(b"\"1;1;2;6#1;2;100;0;0@!3?~#0;2;0;0;100$")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (5, 6));
        assert_eq!(bitmap.pixel(0, 0), Some(RED));
        assert_eq!(bitmap.pixel(0, 1), Some(BLUE), "under the painting");
        assert_eq!(bitmap.pixel(1, 5), Some(BLUE), "beside it");
        assert_eq!(bitmap.pixel(2, 0), Some(CLEAR), "past the area");
        assert_eq!(bitmap.pixel(4, 5), Some(RED));
        // Raster attributes after the first sixel, alone and after others.
        let payload = sixel_payload(b"#1;2;100;0;0@\"1;1;2;6$");
        assert_eq!(payload.size(), Some((2, 6)));
        let bitmap = payload.decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (2, 6));
        assert_eq!(bitmap.colours(), vec![(CLEAR, 11), (RED, 1)]);
        let bitmap = sixel_payload(b"\"1;1;2;6#1;2;100;0;0@\"1;1;3;8$")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (3, 8));
        assert_eq!(bitmap.pixel(1, 5), Some([0, 0, 0, 255]), "in the first");
        assert_eq!(bitmap.pixel(2, 0), Some(CLEAR), "beside it");
        assert_eq!(bitmap.pixel(0, 6), Some(CLEAR), "below it");
        // With no height declared, xterm fills one row.
        let bitmap = sixel_payload(b"\"1;1;3#1;2;100;0;0~")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (3, 6));
        assert_eq!(bitmap.pixel(2, 0), Some([0, 0, 0, 255]));
        assert_eq!(bitmap.pixel(2, 1), Some(CLEAR));
        // Raster attributes alone: the background, in the VT340's black.
        let bitmap = sixel_payload(b"\"1;1;2;6$").decode().expect("decodes");
        assert_eq!(bitmap.colours(), vec![([0, 0, 0, 255], 12)]);
    }

    /// The background select is in the JSON only where it is not 0 (#766). A
    /// payload with the default header writes the document earlier releases
    /// wrote, and one they wrote, which never recorded `P2`, reads back as 0
    /// and decodes with the background. One with `P2 = 1` keeps it through
    /// the round trip.
    #[cfg(all(feature = "serde", feature = "decode"))]
    #[test]
    fn the_background_select_is_in_json_only_where_it_is_not_zero() {
        let data = b"\"1;1;4;12#1;2;100;0;0~~";
        let opaque = sixel_payload(data);
        let json = serde_json::to_string(&opaque).unwrap();
        assert!(!json.contains("background_select"), "{json}");
        let transparent = sixel_under_header(b"0;1;0", data);
        let json = serde_json::to_string(&transparent).unwrap();
        assert!(json.ends_with(",\"background_select\":1}"), "{json}");
        let back: GraphicsPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back, transparent);
        assert_eq!(back.decode().unwrap().pixel(3, 0), Some([0, 0, 0, 0]));
        let earlier = json.replace(",\"background_select\":1", "");
        let back: GraphicsPayload = serde_json::from_str(&earlier).unwrap();
        assert_eq!(back, opaque);
        assert_eq!(back.decode().unwrap().pixel(3, 0), Some([0, 0, 0, 255]));
    }

    /// The one graphics enum whose JSON is the variant's name (#984): 0.11.2
    /// to 0.11.16 refuse a whole saved screen over any other spelling, so
    /// that name is still written. Both are read, so that a later release can
    /// change what is written without 0.12 refusing it.
    #[cfg(feature = "serde")]
    #[test]
    fn a_transmission_writes_the_json_0_11_reads_and_reads_both_spellings() {
        for (variant, written, other) in [
            (GraphicsTransmission::Direct, r#""Direct""#, r#""direct""#),
            (GraphicsTransmission::File, r#""File""#, r#""file""#),
            (
                GraphicsTransmission::TempFile,
                r#""TempFile""#,
                r#""temp_file""#,
            ),
            (
                GraphicsTransmission::SharedMemory,
                r#""SharedMemory""#,
                r#""shared_memory""#,
            ),
            (
                GraphicsTransmission::Other(b'x'),
                r#"{"Other":120}"#,
                r#"{"other":120}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&variant).unwrap(), written);
            for json in [written, other] {
                let back: GraphicsTransmission = serde_json::from_str(json).unwrap();
                assert_eq!(back, variant, "{json}");
            }
        }
        // And in the payload that carries it.
        let written = serde_json::to_string(&kitty_payload(b"a=T,f=24,s=2,v=1,t=f", b"")).unwrap();
        let other = written.replace(r#""transmission":"File""#, r#""transmission":"file""#);
        assert_ne!(written, other, "{written}");
        for json in [written, other] {
            let back: GraphicsPayload = serde_json::from_str(&json).unwrap();
            assert_eq!(
                back.transmission(),
                Some(GraphicsTransmission::File),
                "{json}"
            );
        }
    }

    /// The fields a struct hands a serializer that is not human-readable,
    /// by name, in order, and nothing else: what a format without field
    /// names, postcard or bincode, writes, and reads back by position.
    #[cfg(all(feature = "serde", feature = "decode"))]
    pub(crate) struct FieldNames(pub(crate) Vec<&'static str>);

    /// Anything [`FieldNames`] is handed but a struct.
    #[cfg(all(feature = "serde", feature = "decode"))]
    #[derive(Debug)]
    pub(crate) struct NotAStruct;

    #[cfg(all(feature = "serde", feature = "decode"))]
    impl fmt::Display for NotAStruct {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("only a struct's field names are recorded")
        }
    }

    #[cfg(all(feature = "serde", feature = "decode"))]
    impl std::error::Error for NotAStruct {}

    #[cfg(all(feature = "serde", feature = "decode"))]
    impl serde::ser::Error for NotAStruct {
        fn custom<T: fmt::Display>(_: T) -> Self {
            NotAStruct
        }
    }

    /// The methods [`FieldNames`] refuses, each with the arguments it takes.
    #[cfg(all(feature = "serde", feature = "decode"))]
    macro_rules! not_a_struct {
        ($($method:ident($($arg:ty),*) -> $ok:ty;)*) => {$(
            fn $method(self, $(_: $arg),*) -> Result<$ok, NotAStruct> {
                Err(NotAStruct)
            }
        )*};
    }

    #[cfg(all(feature = "serde", feature = "decode"))]
    impl serde::Serializer for &mut FieldNames {
        type Ok = ();
        type Error = NotAStruct;
        type SerializeSeq = serde::ser::Impossible<(), NotAStruct>;
        type SerializeTuple = serde::ser::Impossible<(), NotAStruct>;
        type SerializeTupleStruct = serde::ser::Impossible<(), NotAStruct>;
        type SerializeTupleVariant = serde::ser::Impossible<(), NotAStruct>;
        type SerializeMap = serde::ser::Impossible<(), NotAStruct>;
        type SerializeStruct = Self;
        type SerializeStructVariant = serde::ser::Impossible<(), NotAStruct>;

        fn is_human_readable(&self) -> bool {
            false
        }

        fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self, NotAStruct> {
            Ok(self)
        }

        not_a_struct! {
            serialize_bool(bool) -> (); serialize_i8(i8) -> (); serialize_i16(i16) -> ();
            serialize_i32(i32) -> (); serialize_i64(i64) -> (); serialize_u8(u8) -> ();
            serialize_u16(u16) -> (); serialize_u32(u32) -> (); serialize_u64(u64) -> ();
            serialize_f32(f32) -> (); serialize_f64(f64) -> (); serialize_char(char) -> ();
            serialize_str(&str) -> (); serialize_bytes(&[u8]) -> (); serialize_none() -> ();
            serialize_unit() -> (); serialize_unit_struct(&'static str) -> ();
            serialize_unit_variant(&'static str, u32, &'static str) -> ();
            serialize_seq(Option<usize>) -> Self::SerializeSeq;
            serialize_tuple(usize) -> Self::SerializeTuple;
            serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
            serialize_tuple_variant(&'static str, u32, &'static str, usize)
                -> Self::SerializeTupleVariant;
            serialize_map(Option<usize>) -> Self::SerializeMap;
            serialize_struct_variant(&'static str, u32, &'static str, usize)
                -> Self::SerializeStructVariant;
        }

        fn serialize_some<T: ?Sized + serde::Serialize>(self, _: &T) -> Result<(), NotAStruct> {
            Err(NotAStruct)
        }

        fn serialize_newtype_struct<T: ?Sized + serde::Serialize>(
            self,
            _: &'static str,
            _: &T,
        ) -> Result<(), NotAStruct> {
            Err(NotAStruct)
        }

        fn serialize_newtype_variant<T: ?Sized + serde::Serialize>(
            self,
            _: &'static str,
            _: u32,
            _: &'static str,
            _: &T,
        ) -> Result<(), NotAStruct> {
            Err(NotAStruct)
        }
    }

    #[cfg(all(feature = "serde", feature = "decode"))]
    impl serde::ser::SerializeStruct for &mut FieldNames {
        type Ok = ();
        type Error = NotAStruct;

        // The value is not serialized: its name is what is recorded.
        fn serialize_field<T: ?Sized + serde::Serialize>(
            &mut self,
            name: &'static str,
            _: &T,
        ) -> Result<(), NotAStruct> {
            self.0.push(name);
            Ok(())
        }

        fn end(self) -> Result<(), NotAStruct> {
            Ok(())
        }
    }

    /// A format without field names reads a struct's fields by position, so
    /// the background select is written there whatever its value, 0
    /// included (#766). The derive's `skip_serializing_if` left it out at
    /// 0, as the JSON does, and such a format then read the next field in
    /// its place: a `Screen` holding any payload, default header or kitty,
    /// stopped reading back from its own bytes, where 0.11.10's did. Every
    /// field is written, in the order the derived `Deserialize` reads them.
    /// The JSON leaves the field out at 0 alone.
    #[cfg(all(feature = "serde", feature = "decode"))]
    #[test]
    fn the_background_select_is_always_written_without_field_names() {
        use serde::Serialize as _;
        const ALL: [&str; 13] = [
            "protocol",
            "action",
            "format",
            "compressed",
            "transmission",
            "id",
            "size",
            "cells",
            "chunks",
            "bytes",
            "at",
            "data",
            "background_select",
        ];
        let data = b"\"1;1;4;12#1;2;100;0;0~~";
        let kitty = kitty_payload(b"a=T,f=24,s=2,v=1", base64(&[0; 6]).as_bytes());
        for (payload, select) in [
            (sixel_payload(data), 0),
            (sixel_under_header(b"0;1;0", data), 1),
            (sixel_under_header(b"0;2;0", data), 2),
            (kitty, 0),
        ] {
            assert_eq!(payload.background_select, select);
            let mut names = FieldNames(Vec::new());
            payload.serialize(&mut names).expect("a struct");
            assert_eq!(names.0, ALL, "P2 = {select}, not human-readable");
            let json = serde_json::to_string(&payload).unwrap();
            if select == 0 {
                assert!(!json.contains("background_select"), "{json}");
            } else {
                let written = format!(",\"background_select\":{select}}}");
                assert!(json.ends_with(&written), "{json}");
            }
        }
    }

    /// A VT340 starts with its colour map in registers 0 to 15 and draws in
    /// register 15 until the image selects another (vt340test's
    /// `colormap/colormap.md`; xterm's `graphics.c`, `case 340`). Both
    /// decoded to a 2x0 image, while the sixel meter moved the cursor past
    /// six rows of it (#699).
    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_that_defines_no_colours_paints_in_the_vt340_colour_map() {
        // Register 15, 80,80,80 %: nothing selected.
        let bitmap = sixel_payload(b"~~").decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (2, 6));
        assert_eq!(bitmap.colours(), vec![([204, 204, 204, 255], 12)]);
        // Register 2, 80,13,13 %: selected, never defined.
        let bitmap = sixel_payload(b"#2~~").decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (2, 6));
        assert_eq!(bitmap.colours(), vec![([204, 33, 33, 255], 12)]);
        // The table converts as a defined register does, so a test may
        // spell a default out and get the same pixel.
        for (register, rgb) in [(1, "20;20;80"), (7, "53;53;53"), (9, "33;33;60")] {
            let defined = format!("#{register};2;{rgb}~");
            assert_eq!(
                sixel_payload(defined.as_bytes()).decode().expect("decodes"),
                sixel_payload(format!("#{register}~").as_bytes())
                    .decode()
                    .expect("decodes"),
                "register {register}"
            );
        }
        // Past the table a register is black rather than nothing, also one
        // past the 256 seeded up front; and a register the sixel defines is
        // still its own.
        let bitmap = sixel_payload(b"#16~#300~#15;2;0;100;0~")
            .decode()
            .expect("decodes");
        assert_eq!(bitmap.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(bitmap.pixel(1, 0), Some([0, 0, 0, 255]));
        assert_eq!(bitmap.pixel(2, 0), Some([0, 255, 0, 255]));
    }

    /// A repeat with a count of zero, or with none, repeats its sixel once:
    /// "If the repeat count is zero or omitted, it is treated as 1" (xterm's
    /// `graphics_sixel.c`), and Windows Terminal's parser reads a numeric
    /// parameter the same way (`VTParameter`, "both 0 and omitted values
    /// will default to 1"). Here the sixel was neither painted nor advanced
    /// past, so each of these decoded a column narrow, 2x6 (#698).
    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_repeat_of_zero_or_of_no_count_repeats_once() {
        for body in [&b"#1;2;100;0;0#1~!0~~"[..], b"#1;2;100;0;0#1~!~~"] {
            let bitmap = sixel_payload(body).decode().expect("decodes");
            let body = String::from_utf8_lossy(body);
            assert_eq!((bitmap.width(), bitmap.height()), (3, 6), "{body}");
            assert_eq!(bitmap.pixel(1, 0), Some([255, 0, 0, 255]), "{body}");
            assert_eq!(bitmap.colours(), vec![([255, 0, 0, 255], 18)], "{body}");
        }
        // A sixel that sets no pixel still advances by its one repeat, as
        // `?` alone does: the column it skips is left unpainted.
        for body in [&b"#1;2;100;0;0!0?~"[..], b"#1;2;100;0;0!?~"] {
            let bitmap = sixel_payload(body).decode().expect("decodes");
            let body = String::from_utf8_lossy(body);
            assert_eq!((bitmap.width(), bitmap.height()), (2, 6), "{body}");
            assert_eq!(bitmap.pixel(0, 0), Some([0, 0, 0, 0]), "{body}");
            assert_eq!(bitmap.pixel(1, 0), Some([255, 0, 0, 255]), "{body}");
        }
        // A count that is given is still the count.
        let bitmap = sixel_payload(b"#1;2;100;0;0!1~!2~")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (3, 6));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn sixel_bands_stack_downwards_and_carriage_returns_overprint() {
        // Two bands, and a `$` that goes back to paint the second colour
        // over the first band's second column. With no background (`P2 =
        // 1`), so that the second band shows it was not painted (#766).
        let bitmap = sixel_under_header(b"0;1;0", b"\"1;1;2;12#0;2;100;0;0~~$#1;2;0;0;100?~-#0??-")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (2, 12));
        assert_eq!(bitmap.pixel(0, 0), Some([255, 0, 0, 255]), "first colour");
        assert_eq!(bitmap.pixel(1, 0), Some([0, 0, 255, 255]), "overprinted");
        assert_eq!(bitmap.pixel(0, 6), Some([0, 0, 0, 0]), "second band");
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_sixel_without_raster_attributes_takes_its_size_from_its_data() {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(20, b"#0;2;100;100;100!3~-", true, usize::MAX);
        let bitmap = builder
            .finish()
            .expect("a payload")
            .decode()
            .expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (3, 6));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn colours_are_counted_most_common_first() {
        let mut raw = vec![0u8; 0];
        for _ in 0..3 {
            raw.extend_from_slice(&[1, 2, 3, 255]);
        }
        raw.extend_from_slice(&[9, 9, 9, 255]);
        let data = base64(&raw);
        let payload = kitty_payload(b"a=T,f=32,s=4,v=1", data.as_bytes());
        let colours = payload.decode().expect("decodes").colours();
        assert_eq!(colours[0], ([1, 2, 3, 255], 3));
        assert_eq!(colours[1], ([9, 9, 9, 255], 1));
    }

    /// Equal counts come out in the order the colours first appear, so the
    /// answer is a property of the image rather than of a hash seed. Both
    /// orders, so a test that happened to agree by luck is ruled out.
    #[cfg(feature = "decode")]
    #[test]
    fn colours_break_ties_by_first_appearance() {
        let a = [1, 1, 1, 255];
        let b = [2, 2, 2, 255];
        let c = [3, 3, 3, 255];
        let image = |pixels: &[[u8; 4]]| {
            let raw: Vec<u8> = pixels.iter().flatten().copied().collect();
            let data = base64(&raw);
            kitty_payload(
                format!("a=T,f=32,s={},v=1", pixels.len()).as_bytes(),
                data.as_bytes(),
            )
            .decode()
            .expect("decodes")
            .colours()
        };
        assert_eq!(image(&[a, b, b, a, c]), vec![(a, 2), (b, 2), (c, 1)]);
        assert_eq!(image(&[b, a, a, b, c]), vec![(b, 2), (a, 2), (c, 1)]);
        // And the count still wins over appearance.
        assert_eq!(image(&[a, b, b]), vec![(b, 2), (a, 1)]);
    }

    /// A 512x512 image with every pixel a distinct colour — the shape of a
    /// photograph or a screenshot, and the one the issue extrapolated to
    /// seven seconds under the old per-pixel scan. The time is not asserted
    /// (a timing assertion is a flake waiting to happen); what is asserted
    /// is that the answer is complete and in raster order, which the
    /// quadratic version also got right, only slowly.
    #[cfg(feature = "decode")]
    #[test]
    fn colours_on_a_photograph_sized_image_completes() {
        let side = 512u32;
        let pixels = (side * side) as usize;
        let mut raw = Vec::with_capacity(pixels * 4);
        for i in 0..pixels {
            // i < 2^24, so the RGB triple is unique per pixel.
            raw.extend_from_slice(&[(i >> 16) as u8, (i >> 8) as u8, i as u8, 0xff]);
        }
        let data = base64(&raw);
        let bitmap = kitty_payload(
            format!("a=T,f=32,s={side},v={side}").as_bytes(),
            data.as_bytes(),
        )
        .decode()
        .expect("decodes");
        let colours = bitmap.colours();
        assert_eq!(colours.len(), pixels, "every pixel is its own colour");
        assert!(colours.iter().all(|&(_, count)| count == 1));
        // All tied at one, so the order is raster order.
        assert_eq!(colours[0].0, [0, 0, 0, 0xff]);
        assert_eq!(colours[1].0, [0, 0, 1, 0xff]);
        assert_eq!(colours[pixels - 1].0, [3, 0xff, 0xff, 0xff]);
    }

    #[cfg(feature = "decode")]
    #[test]
    fn hls_colours_are_refused_rather_than_converted() {
        let mut builder = GraphicsBuilder::default();
        builder.sixel_chunk(30, b"\"1;1;1;6#0;1;120;50;100~-", true, usize::MAX);
        assert!(matches!(
            builder.finish().expect("a payload").decode(),
            Err(DecodeError::Unsupported(_))
        ));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_colour_in_an_unknown_space_leaves_the_register_as_it_was() {
        // Register 1 is defined blue; colour spaces 3 and 0 are neither
        // HLS nor RGB, so xterm ignores both definitions.
        for space in [0, 3] {
            let data = format!("#1;2;0;0;100#1;{space};10;20;30#1!3~");
            let bitmap = sixel_payload(data.as_bytes()).decode().expect("decodes");
            assert_eq!(
                bitmap.colours(),
                vec![([0, 0, 255, 255], 18)],
                "space {space}"
            );
        }
        // Undefined before, the register keeps its VT340 default.
        let bitmap = sixel_payload(b"#1;3;10;20;30#1!3~")
            .decode()
            .expect("decodes");
        assert_eq!(bitmap.colours(), vec![([51, 51, 204, 255], 18)]);
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_colour_with_a_component_over_100_is_ignored() {
        // Register 1 is defined blue, then given a red component of 150:
        // xterm ignores that definition, so the columns stay blue.
        let bitmap = sixel_payload(b"#1;2;0;0;100#1;2;150;0;0$#1!3~")
            .decode()
            .expect("decodes");
        let top: Vec<[u8; 4]> = (0..bitmap.width())
            .map(|x| bitmap.pixel(x, 0).unwrap())
            .collect();
        assert_eq!(top, [[0, 0, 255, 255]; 3]);
        // 100 itself is in range.
        let bitmap = sixel_payload(b"#1;2;100;0;0#1~").decode().expect("decodes");
        assert_eq!(bitmap.pixel(0, 0), Some([255, 0, 0, 255]));
    }

    /// A definition xterm refuses is a data error there:
    /// `parse_sixel_char` returns from the byte at which it finds the error
    /// without carrying it out (`graphics_sixel.c`). For a definition with a
    /// value out of range, or too few or too many of them, that is the byte
    /// that ends the list, so a `~` after it paints nothing and a `#`
    /// selects nothing. For an empty parameter, or a seventh, it is the byte
    /// after that parameter, which may be a `;`: what follows the list is
    /// then carried out (#939).
    #[cfg(feature = "decode")]
    #[test]
    fn a_refused_colour_definition_drops_the_byte_xterm_finds_the_error_at() {
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let top = |data: &[u8]| -> Vec<[u8; 4]> {
            let bitmap = sixel_payload(data).decode().expect("decodes");
            (0..bitmap.width())
                .map(|x| bitmap.pixel(x, 0).unwrap())
                .collect()
        };
        for (refused, columns) in [
            ("#1;2;150;0;0", 2),
            ("#1;2;100;0;0;7", 2),
            ("#1;2;100;0;0;", 2),
            ("#1;2;100;0;0;7;8", 2),
            ("#1;2;100;0;0;;", 2),
            ("#1;2;100;0", 2),
            ("#1;2", 2),
            ("#1;", 2),
            ("#1;2;100;0;", 2),
            ("#1;3;100;0;0", 2),
            ("#1;1;400;50;100", 2),
            // The error is at a `;`.
            ("#1;;50", 3),
            ("#1;2;;100;0", 3),
            ("#1;2;100;;0", 3),
            ("#1;2;100;0;;7", 3),
            ("#1;2;100;0;0;7;8;", 3),
        ] {
            let data = format!("#1;2;0;0;100{refused}~~~");
            assert_eq!(top(data.as_bytes()), vec![BLUE; columns], "{refused}");
        }
        // The `#` that ends one selects nothing: its digits are stray, and
        // register 1, which the refused definition selected, paints.
        assert_eq!(top(b"#1;2;0;0;100#2;2;0;100;0#1;2;255;0;0#2~~~"), [BLUE; 3]);
        // Whitespace inside the parameters is skipped, so the byte after a
        // space is the one that ends the definition.
        assert_eq!(top(b"#1;2; 100;0;0 ~"), [[255, 0, 0, 255]]);
        assert_eq!(top(b"#1;2;0;0;100#1;2;150; 0;0 ~~~"), [BLUE; 2]);
    }

    /// xterm keeps the register each pixel was painted with, not its colour,
    /// and draws the image through the registers as the stream leaves them
    /// (`set_sixel` in `graphics_sixel.c`, `refresh_graphic` in
    /// `graphics.c`): a register redefined after painting repaints all of
    /// it, and a painted pixel and the background fill drawn from one
    /// register are never two colours (#842).
    #[cfg(feature = "decode")]
    #[test]
    fn a_register_redefined_after_painting_draws_in_its_last_colour() {
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        let top = |bitmap: Bitmap| -> Vec<[u8; 4]> {
            (0..bitmap.width())
                .map(|x| bitmap.pixel(x, 0).unwrap())
                .collect()
        };
        // Register 1 paints three columns red, is redefined blue, and paints
        // three more.
        let redefined = sixel_under_header(b"0;1", b"#1;2;100;0;0#1!3~#1;2;0;0;100!3~")
            .decode()
            .expect("decodes");
        assert_eq!(top(redefined), [BLUE; 6]);
        // Register 0 paints two columns red and is redefined green; the
        // default background fills the other two columns of the 4x6 raster
        // with it.
        let background = sixel_under_header(b"0;0", b"\"1;1;4;6#0;2;100;0;0#0!2~#0;2;0;100;0$")
            .decode()
            .expect("decodes");
        assert_eq!(top(background), [GREEN; 4]);
    }

    #[test]
    fn the_debug_rendering_stays_short_enough_for_a_log() {
        let payload = kitty_payload(b"a=T,f=32,o=z,s=954,v=133,i=7,c=106,r=7", &[b'A'; 4096]);
        let rendered = format!("{payload:?}");
        assert!(rendered.len() < 120, "{rendered}");
        assert!(rendered.contains("954x133px"), "{rendered}");
        assert!(rendered.contains("106x7cells"), "{rendered}");
        assert!(!rendered.contains("AAAA"), "the data must not be in it");
    }

    /// The `Display` strings are the crate's contract with its callers, and the
    /// `f={value}` arm of `GraphicsFormat` had no coverage at all — a value
    /// other than 24/32/100 is the only input that reaches it.
    #[test]
    fn protocols_and_formats_render_as_their_names() {
        assert_eq!(GraphicsProtocol::Kitty.to_string(), "kitty");
        assert_eq!(GraphicsProtocol::Sixel.to_string(), "sixel");
        assert_eq!(GraphicsFormat::Rgb.to_string(), "rgb");
        assert_eq!(GraphicsFormat::Rgba.to_string(), "rgba");
        assert_eq!(GraphicsFormat::Png.to_string(), "png");
        assert_eq!(GraphicsFormat::Sixel.to_string(), "sixel");
        assert_eq!(GraphicsFormat::Other(99).to_string(), "f=99");
    }

    /// An unrecognized `f=` value must survive the parser as `Other`, never be
    /// guessed into a named format — driven through the real builder rather
    /// than hand-constructed, so a broken `f=` parse fails here.
    #[test]
    fn an_unknown_kitty_format_survives_named_and_rendered() {
        let payload = kitty_payload(b"a=T,f=99,s=1,v=1", b"AAAA");
        assert_eq!(payload.format(), GraphicsFormat::Other(99));
        assert_eq!(payload.format().to_string(), "f=99");
    }

    /// These are the strings a user actually reads when a decode is refused,
    /// so their exact wording is load-bearing (#181); the `assert_error`
    /// function pins the `std::error::Error` impl at compile time.
    #[cfg(feature = "decode")]
    #[test]
    fn every_decode_error_names_its_reason_and_is_an_error() {
        fn assert_error<E: std::error::Error>() {}
        assert_error::<DecodeError>();

        assert_eq!(
            DecodeError::NotCaptured.to_string(),
            "the payload was counted but not kept — raise TerminalBuilder::capture_graphics"
        );
        assert_eq!(
            DecodeError::NoImage(GraphicsAction::Delete).to_string(),
            "a Delete action carries no image data"
        );
        assert_eq!(
            DecodeError::Unsupported("kitty f=100 (PNG)").to_string(),
            "termlens does not decode kitty f=100 (PNG)"
        );
        assert_eq!(
            DecodeError::Malformed("bad base64").to_string(),
            "the payload carries bad base64"
        );
        assert_eq!(
            DecodeError::TooLarge("a sixel wider than 4096 pixels").to_string(),
            "termlens will not decode a sixel wider than 4096 pixels"
        );
    }

    /// The terse form is deliberate — a `Screen` is embedded in every error,
    /// and a derived `Debug` would dump the pixels into the log. This test is
    /// the fence against a `#[derive(Debug)]` being restored over the manual impl.
    #[cfg(feature = "decode")]
    #[test]
    fn a_bitmap_debugs_as_dimensions_only() {
        let raw = [0x40u8; 8];
        let bitmap = kitty_payload(b"a=T,f=32,s=2,v=1", base64(&raw).as_bytes())
            .decode()
            .expect("decodes");
        assert_eq!(format!("{bitmap:?}"), "Bitmap 2x1");
    }

    /// The encoder side of what `decode_base64` undoes — tests only.
    #[cfg(feature = "decode")]
    fn base64(data: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for group in data.chunks(3) {
            let mut bits = 0u32;
            for (index, byte) in group.iter().enumerate() {
                bits |= u32::from(*byte) << (16 - 8 * index);
            }
            for index in 0..=group.len() {
                out.push(ALPHABET[(bits >> (18 - 6 * index) & 0x3f) as usize] as char);
            }
            for _ in group.len()..3 {
                out.push('=');
            }
        }
        out
    }
}
