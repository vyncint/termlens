//! Inline graphics, end to end: a real program transmits a real image into a
//! real PTY, and the test asserts what came off the wire.
//!
//! The `image-echo` fixture draws a 4×2 image whose every pixel is known, at
//! a known cursor position, with labels above and below it. That makes three
//! classes of claim assertable that no content predicate can reach, because
//! none of them changes a cell:
//!
//! - **that** an image went out, and how many — counted as images rather
//!   than as escapes, so the protocol's 4096-byte chunking cannot inflate it
//!   and a delete cannot pose as a transmission;
//! - **where** it landed and how big it declared itself, which is what keeps
//!   a picture in step with the text laid out around it;
//! - **what it depicted**, with the `decode` feature.

use std::time::Duration;

use termlens::{GraphicsAction, GraphicsFormat, GraphicsProtocol, Screen, Terminal};

mod common;
use common as util;

fn spawn(mode: &str) -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(40, 10)
        .timeout(Duration::from_secs(30))
        .env_clear()
        .arg(mode)
        .spawn(util::fixture_bin("image-echo"))
}

/// The fixture draws its lower label last, so a screen carrying it carries
/// the payload above it too.
fn drawn(screen: &Screen) -> bool {
    screen.contains("done")
}

/// Drive one mode to completion and hand back the settled screen.
fn run(mode: &str) -> termlens::Result<(Terminal, Screen)> {
    let mut terminal = spawn(mode)?;
    terminal.wait_until(drawn)?;
    let screen = terminal.screen();
    Ok((terminal, screen))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_transmitted_image_is_counted_and_described() -> termlens::Result<()> {
    let (_terminal, screen) = run("kitty")?;
    let seen = screen.graphics();
    assert_eq!(seen.kitty(), 1, "one image: {seen:?}");
    assert_eq!(seen.sixel(), 0);
    assert_eq!(seen.deletes(), 0);
    assert!(!seen.is_empty());

    let image = seen.last().expect("a payload");
    assert_eq!(image.protocol(), GraphicsProtocol::Kitty);
    assert_eq!(image.action(), GraphicsAction::TransmitAndPlace);
    assert_eq!(image.format(), GraphicsFormat::Rgba);
    assert!(image.compressed(), "the fixture zlib's it");
    assert_eq!(image.id(), Some(7));
    assert_eq!(image.size(), Some((4, 2)), "the size it declared");
    assert_eq!(image.cells(), Some((2, 1)), "pinned to the cells reserved");
    assert!(image.bytes() > 0);
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn an_image_is_stamped_with_the_cell_it_was_placed_on() -> termlens::Result<()> {
    // The fixture moves to row 2, column 5 (1-based) and transmits there.
    // This is the one fact about an image that lives in the grid rather than
    // in the payload — and the one an application gets wrong when a picture
    // drifts out from under its own labels.
    for mode in ["kitty", "sixel"] {
        let (_terminal, screen) = run(mode)?;
        let seen = screen.graphics();
        let image = seen.last().expect("a payload");
        assert_eq!(image.at(), (1, 4), "{mode} landed at {:?}", image.at());
    }
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_chunked_transmission_is_one_image_not_three() -> termlens::Result<()> {
    // The protocol caps a payload at 4096 bytes and continues with `m=1`, so
    // every image of consequence arrives in several escapes. Counting each
    // one reported a single chart as several pictures — and the
    // continuations carry no control block, so nothing could be said about
    // those "pictures" either.
    let (_terminal, chunked) = run("kitty-chunks")?;
    let (_terminal, whole) = run("kitty-plain")?;

    let chunked_seen = chunked.graphics();
    let whole_seen = whole.graphics();
    assert_eq!(chunked_seen.kitty(), 1, "{chunked_seen:?}");
    assert_eq!(whole_seen.kitty(), 1, "{whole_seen:?}");

    let split = chunked_seen.last().expect("a payload");
    let single = whole_seen.last().expect("a payload");
    assert!(split.chunks() > 1, "the fixture split it: {split:?}");
    assert_eq!(single.chunks(), 1);
    // Same image, so the same data — however it was cut up on the way.
    assert_eq!(split.data(), single.data());
    assert_eq!(split.size(), single.size());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_delete_is_not_an_image_transmitted() -> termlens::Result<()> {
    // An application that tears down what it drew and one that draws twice
    // as much are opposite behaviours; folding a delete into the image count
    // made them the same number.
    let (_terminal, screen) = run("delete")?;
    let seen = screen.graphics();
    assert_eq!(seen.kitty(), 1, "one image: {seen:?}");
    assert_eq!(seen.deletes(), 1, "and one teardown: {seen:?}");
    assert_eq!(seen.total(), 1);

    let payloads = seen.payloads();
    assert_eq!(
        payloads.len(),
        2,
        "both are still on the wire: {payloads:?}"
    );
    assert_eq!(payloads[1].action(), GraphicsAction::Delete);
    assert_eq!(payloads[1].id(), Some(7));
    assert!(!payloads[1].action().carries_image());
    Ok(())
}

#[test]
fn a_program_that_draws_no_image_reports_none() -> termlens::Result<()> {
    // The negative assertion, which is the one this exists for as often as
    // not: "this must render as text in every terminal, and never go out as
    // an image".
    let (_terminal, screen) = run("none")?;
    let seen = screen.graphics();
    assert!(seen.is_empty(), "{seen:?}");
    assert_eq!(seen.bytes(), 0);
    assert!(seen.payloads().is_empty());
    assert!(seen.last().is_none());
    Ok(())
}

#[test]
fn the_image_leaves_the_text_around_it_alone() -> termlens::Result<()> {
    // Nothing about a payload touches the grid, which is exactly why the
    // counters exist — and it is worth one assertion that the emulator did
    // not quietly start rendering one.
    let (_terminal, screen) = run("kitty")?;
    assert!(screen.contains("label above"), "{screen}");
    assert!(screen.contains("label below"), "{screen}");
    // The payload was transmitted at row 1, and the row is untouched.
    assert_eq!(screen.row_text(1).trim(), "", "{screen}");
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_bounded_capture_keeps_the_counts_and_drops_the_bytes() -> termlens::Result<()> {
    // The budget is a memory bound, not an observation bound: every count
    // and every declared fact survives it, and only the data goes.
    let mut terminal = Terminal::builder()
        .size(40, 10)
        .timeout(Duration::from_secs(30))
        .env_clear()
        .capture_graphics(0)
        .arg("kitty")
        .spawn(util::fixture_bin("image-echo"))?;
    terminal.wait_until(drawn)?;
    let screen = terminal.screen();
    let seen = screen.graphics();

    assert_eq!(seen.kitty(), 1, "still counted: {seen:?}");
    let image = seen.last().expect("a payload");
    assert_eq!(image.size(), Some((4, 2)), "still described");
    assert!(image.bytes() > 0, "still measured");
    assert_eq!(image.data(), None, "and not kept");
    Ok(())
}

#[cfg(feature = "decode")]
mod decoded {
    use super::*;
    use termlens::DecodeError;

    /// GitHub Primer's brightest contribution green — the fixture's colour,
    /// and the reason this crate can now say "the image was green" at all.
    const GREEN: [u8; 4] = [0x39, 0xd3, 0x53, 0xff];
    const BLUE: [u8; 4] = [0x00, 0x00, 0xff, 0xff];

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn a_kitty_image_decodes_into_the_pixels_that_were_drawn() -> termlens::Result<()> {
        // The claim the whole feature exists for: not "an image of about the
        // right size went out", but "*this* image went out".
        for mode in ["kitty", "kitty-plain", "kitty-chunks"] {
            let (_terminal, screen) = run(mode)?;
            let seen = screen.graphics();
            let bitmap = seen
                .last()
                .expect("a payload")
                .decode()
                .unwrap_or_else(|error| panic!("{mode}: {error}"));

            assert_eq!((bitmap.width(), bitmap.height()), (4, 2), "{mode}");
            assert_eq!(bitmap.pixel(0, 0), Some(GREEN), "{mode}");
            assert_eq!(bitmap.pixel(1, 1), Some(GREEN), "{mode}");
            assert_eq!(bitmap.pixel(2, 0), Some(BLUE), "{mode}");
            // The fourth column is transparent, and kitty has the alpha
            // channel to say so.
            assert_eq!(bitmap.pixel(3, 0), Some([0, 0, 0, 0]), "{mode}");
            assert_eq!(bitmap.pixel(4, 0), None, "out of bounds is None");

            let colours = bitmap.colours();
            assert_eq!(colours[0], (GREEN, 4), "{mode}: {colours:?}");
        }
        Ok(())
    }

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn a_sixel_decodes_into_the_pixels_that_were_painted() -> termlens::Result<()> {
        let (_terminal, screen) = run("sixel")?;
        let seen = screen.graphics();
        let image = seen.last().expect("a payload");
        assert_eq!(image.protocol(), GraphicsProtocol::Sixel);
        assert_eq!(image.format(), GraphicsFormat::Sixel);
        assert_eq!(image.size(), Some((4, 2)), "from its raster attributes");

        let bitmap = image.decode().expect("decodes");
        assert_eq!((bitmap.width(), bitmap.height()), (4, 2));
        assert_eq!(bitmap.pixel(0, 0), Some([0, 255, 0, 255]));
        assert_eq!(bitmap.pixel(1, 1), Some([0, 255, 0, 255]));
        assert_eq!(bitmap.pixel(2, 0), Some([0, 0, 255, 255]));
        // Sixel has no alpha, so a pixel nothing painted reads as
        // transparent rather than as a colour we would have to invent —
        // under the fixture's header, which selects no background
        // (`P2 = 1`). The default one fills it with register 0 (#766).
        assert_eq!(bitmap.pixel(3, 0), Some([0, 0, 0, 0]));
        Ok(())
    }

    /// The colours across the top row of a sixel.
    fn top_row(sixel: &str) -> termlens::Result<Vec<[u8; 4]>> {
        let builder = Terminal::builder().timeout(Duration::from_secs(30));
        let mut t = util::spawn_emit(builder, &["--raw", sixel, "X", "--wait"])?;
        t.wait_until(|s| s.contains("X"))?;
        let payload = t.screen().graphics().last().cloned().expect("a sixel");
        let bitmap = payload.decode().expect("it decodes");
        Ok((0..bitmap.width())
            .map(|x| bitmap.pixel(x, 0).unwrap())
            .collect())
    }

    /// xterm draws every pixel through the colour registers as the image
    /// leaves them, so a register redefined after painting repaints what it
    /// painted, and the background fill from register 0 matches the pixels
    /// painted with it (#842).
    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn a_register_draws_in_the_colour_it_ends_with() -> termlens::Result<()> {
        let (green, blue) = ([0, 255, 0, 255], [0, 0, 255, 255]);
        // Register 1 paints three columns red, is redefined blue, and paints three more.
        let redefined = top_row(r"\eP0;1q#1;2;100;0;0#1!3~#1;2;0;0;100!3~\e\\")?;
        // Register 0 paints two columns red and is redefined green; P2 = 0 fills
        // the other two columns of the 4x6 raster with it.
        let background = top_row(r#"\eP0;0q"1;1;4;6#0;2;100;0;0#0!2~#0;2;0;100;0$\e\\"#)?;
        assert_eq!((redefined, background), (vec![blue; 6], vec![green; 4]));
        Ok(())
    }

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn a_delete_refuses_to_decode_and_says_why() -> termlens::Result<()> {
        let (_terminal, screen) = run("delete")?;
        let seen = screen.graphics();
        let delete = &seen.payloads()[1];
        assert_eq!(
            delete.decode().unwrap_err(),
            DecodeError::NoImage(GraphicsAction::Delete)
        );
        Ok(())
    }

    #[test]
    #[cfg_attr(
        all(windows, not(newer_conpty)),
        ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
    )]
    fn an_uncaptured_payload_names_the_bound_rather_than_guessing() -> termlens::Result<()> {
        let mut terminal = Terminal::builder()
            .size(40, 10)
            .timeout(Duration::from_secs(30))
            .env_clear()
            .capture_graphics(0)
            .arg("kitty")
            .spawn(util::fixture_bin("image-echo"))?;
        terminal.wait_until(drawn)?;
        let screen = terminal.screen();
        let seen = screen.graphics();
        assert_eq!(
            seen.last().expect("a payload").decode().unwrap_err(),
            DecodeError::NotCaptured
        );
        Ok(())
    }
}

/// A terminal declared to speak kitty graphics moves the cursor past a
/// placement as kitty does, onto the image's last row one column past it,
/// and the default terminal, which claims no graphics and so ignores the
/// escape, moves nothing (#588). The builder's `graphics` and `cell_size`
/// are what reach the emulator.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_declared_kitty_terminal_moves_the_cursor_past_a_placement() -> termlens::Result<()> {
    for (graphics, expected) in [
        (termlens::Graphics::Kitty, (1, 3)),
        (termlens::Graphics::None, (0, 0)),
    ] {
        let mut t = util::spawn_emit(
            Terminal::builder()
                .size(20, 4)
                .timeout(Duration::from_secs(30))
                .graphics(graphics)
                .cell_size(10, 20),
            &["--raw", r"\e_Ga=T,f=24,s=1,v=1,c=3,r=2;ESIz\e\\X", "--wait"],
        )?;
        t.wait_until(|s| s.contains("X"))?;
        assert_eq!(t.screen().find("X"), Some(expected), "{graphics:?}");
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
    }
    Ok(())
}

/// kitty reads `P=` and `U=` by value: `P=0` names no parent, so the
/// placement moves the cursor, and `U=2` is a virtual placement, which does
/// not (#844).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn p_and_u_decide_the_cursor_move_by_value() -> termlens::Result<()> {
    for (key, expected) in [("P=0", (1, 3)), ("U=2", (0, 0))] {
        let escape = format!(r"\e_Ga=T,f=24,s=1,v=1,c=3,r=2,{key};ESIz\e\\X");
        let mut t = util::spawn_emit(
            Terminal::builder()
                .size(20, 5)
                .timeout(Duration::from_secs(30))
                .graphics(termlens::Graphics::Kitty)
                .cell_size(10, 20),
            &["--raw", escape.as_str(), "--wait"],
        )?;
        t.wait_until(|s| s.contains("X"))?;
        assert_eq!(t.screen().find("X"), Some(expected), "{key}");
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
    }
    Ok(())
}

/// `emit` with `steps`, on a terminal declared to speak kitty graphics with
/// a 10x20 cell, as the kitty issues' repros use.
fn kitty_emit(steps: &[&str]) -> termlens::Result<Terminal> {
    util::spawn_emit(
        Terminal::builder()
            .size(20, 5)
            .timeout(Duration::from_secs(30))
            .graphics(termlens::Graphics::Kitty)
            .cell_size(10, 20),
        steps,
    )
}

/// A control block that repeats a key is read with the key's last value,
/// as kitty reads it (#843): `X` lands where kitty leaves it. The first
/// value was read, so the first and third were transmitted only and the
/// third taken for a query.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_repeated_kitty_key_takes_its_last_value() -> termlens::Result<()> {
    let mut seen = Vec::new();
    for control in [
        "a=t,f=24,s=1,v=1,c=3,r=2,a=T",
        "a=T,f=24,s=1,v=1,c=3,r=2,c=5",
        "a=q,i=31,f=24,s=1,v=1,c=3,r=2,a=T",
    ] {
        let escape = format!(r"\e_G{control};AAAA\e\\X");
        let mut t = kitty_emit(&["--raw", escape.as_str(), "--wait"])?;
        t.wait_until(|s| s.contains("X"))?;
        seen.push(t.screen().find("X"));
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
    }
    assert_eq!(seen, [Some((1, 3)), Some((1, 5)), Some((1, 3))]);
    Ok(())
}

/// A query that repeats its id is answered with the last one, as kitty
/// answers it (#843). The first was echoed.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_repeated_kitty_id_is_echoed_by_its_last_value() -> termlens::Result<()> {
    let mut t = kitty_emit(&[
        "--raw-mode",
        "--raw",
        r"\e_Ga=q,i=31,s=1,v=1,f=24,i=32;AAAA\e\\",
        "--read",
        "12",
        "|",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("|"))?;
    assert_eq!(t.screen().row_text(0).trim_end(), r"E_Gi=32;OKE\|");
    t.send(termlens::Key::Enter)?;
    t.wait_exit()?;
    Ok(())
}

/// A kitty escape kitty's parser refuses is no command (#841): nothing is
/// counted as an image, and `X` stays where it was. kitty 0.49 refuses each
/// of these, the last three for what the escape declares: "Image too
/// large", no size, and a format it does not know (#940). termlens placed
/// them all.
#[test]
fn a_command_kitty_rejects_is_not_an_image() -> termlens::Result<()> {
    let mut seen = Vec::new();
    for control in [
        "a=T,f=24,s=1,v=1,c=3,r=2,",
        "a=T,f=24,s=1,v=1,c=3,r=2,W=5",
        "a=T,f=24,s=1,v=1,c=3,r=2,o=x",
        "a=T,f=24,s=1,v=1,c=3,r=2,X=-1",
        "a=T,f=24,s=1,v=1,c=3,r=2,i=4294967296",
        "a=T,f=24,s=20000,v=1,c=3,r=2",
        "a=T,f=24,c=3,r=2",
        "a=T,f=99,s=1,v=1,c=3,r=2",
    ] {
        let escape = format!(r"\e_G{control};AAAA\e\\X");
        let mut t = kitty_emit(&["--raw", escape.as_str(), "--wait"])?;
        t.wait_until(|s| s.contains("X"))?;
        let screen = t.screen();
        seen.push((screen.graphics().total(), screen.find("X")));
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
    }
    assert_eq!(seen, [(0, Some((0, 0))); 8]);
    Ok(())
}

/// A query kitty's parser refuses gets no reply (#841): a malformed one,
/// and a feature query (`e=`), whose key kitty 0.49 does not have. Both
/// were answered `OK`. A query kitty refuses for what it declares is
/// answered with kitty's error: too large, no size, and a format kitty does
/// not know (#940).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn a_query_kitty_rejects_is_not_answered() -> termlens::Result<()> {
    let mut replies = Vec::new();
    for control in [
        "a=q,i=31,s=1,v=1,f=24,",
        "a=q,i=31,e=T,U=1,C=1",
        "a=q,i=31,s=20000,v=1,f=24",
        "a=q,i=31,f=24",
        "a=q,i=31,f=99,s=1,v=1",
    ] {
        let escape = format!(r"\e_G{control};AAAA\e\\");
        let mut t = kitty_emit(&[
            "--raw-mode",
            "--raw",
            escape.as_str(),
            "--read-quiet",
            "96",
            "|",
            "--wait",
        ])?;
        t.wait_until(|s| s.contains("|"))?;
        // The error wraps across rows: read it with its spaces taken out.
        replies.push(t.screen().text().split_whitespace().collect::<String>());
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
    }
    assert_eq!(
        replies,
        [
            "|",
            "|",
            r"E_Gi=31;EINVAL:Imagetoolarge,widthorheightgreaterthan10000E\|",
            r"E_Gi=31;EINVAL:Zerowidth/heightnotallowedE\|",
            r"E_Gi=31;EINVAL:Unknownimageformat:99E\|",
        ]
    );
    Ok(())
}
