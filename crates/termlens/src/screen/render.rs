//! Renderings of a [`Screen`] a person can *see*: ANSI for a terminal, SVG
//! for a bug report or a README, HTML for a pull request or a step summary
//! (#248). All three are pure functions of the screen, derived straight
//! from its cells and styles, treat a wide character as one glyph over two
//! columns, and need no dependency.

use std::fmt::Write as _;

use super::{Cell, Color, Screen, Style};

/// The colour a default foreground renders as where a real colour is
/// needed (SVG, HTML); the ANSI rendering leaves the terminal's own.
const DEFAULT_FG: &str = "#d4d4d4";
/// Same for the background.
const DEFAULT_BG: &str = "#1e1e1e";

/// The xterm 256-colour palette as `#rrggbb`.
fn palette(index: u8) -> String {
    const ANSI: [&str; 16] = [
        "#000000", "#cd3131", "#0dbc79", "#e5e510", "#2472c8", "#bc3fbc", "#11a8cd", "#e5e5e5",
        "#666666", "#f14c4c", "#23d18b", "#f5f543", "#3b8eea", "#d670d6", "#29b8db", "#ffffff",
    ];
    match index {
        0..=15 => ANSI[usize::from(index)].to_owned(),
        16..=231 => {
            let i = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * u32::from(v) };
            format!(
                "#{:02x}{:02x}{:02x}",
                level(i / 36),
                level((i / 6) % 6),
                level(i % 6)
            )
        }
        232..=255 => {
            let grey = 8 + 10 * u32::from(index - 232);
            format!("#{grey:02x}{grey:02x}{grey:02x}")
        }
    }
}

fn css_color(color: Color, default: &str) -> String {
    match color {
        Color::Default => default.to_owned(),
        Color::Indexed(i) => palette(i),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

/// The foreground and background a cell is *painted* with, reverse video
/// applied, as CSS colours.
fn painted(style: &Style) -> (String, String) {
    let fg = css_color(style.fg, DEFAULT_FG);
    let bg = css_color(style.bg, DEFAULT_BG);
    if style.reverse {
        (bg, fg)
    } else {
        (fg, bg)
    }
}

/// `fg` faded toward `bg` the way SGR 2 fades a glyph: 60% of the
/// foreground over the background, the colour the SVG's `opacity="0.6"`
/// text composites to over its `<rect>`. Both are `#rrggbb`, as
/// [`css_color`] writes them.
fn dimmed(fg: &str, bg: &str) -> String {
    let channel = |hex: &str, at: usize| u32::from_str_radix(&hex[1 + 2 * at..3 + 2 * at], 16);
    let mut out = String::from("#");
    for at in 0..3 {
        let (Ok(f), Ok(b)) = (channel(fg, at), channel(bg, at)) else {
            unreachable!("css_color writes #rrggbb, got {fg} and {bg}");
        };
        let _ = write!(out, "{:02x}", (f * 6 + b * 4 + 5) / 10);
    }
    out
}

/// The SGR parameters that set `style` from a reset terminal.
fn sgr(style: &Style) -> String {
    let mut params = vec!["0".to_owned()];
    for (on, code) in [
        (style.bold, "1"),
        (style.dim, "2"),
        (style.italic, "3"),
        (style.underline, "4"),
        (style.blink, "5"),
        (style.reverse, "7"),
        (style.conceal, "8"),
        (style.strikethrough, "9"),
    ] {
        if on {
            params.push(code.to_owned());
        }
    }
    match style.fg {
        Color::Default => {}
        Color::Indexed(i @ 0..=7) => params.push((30 + u16::from(i)).to_string()),
        Color::Indexed(i @ 8..=15) => params.push((82 + u16::from(i)).to_string()),
        Color::Indexed(i) => params.push(format!("38;5;{i}")),
        Color::Rgb(r, g, b) => params.push(format!("38;2;{r};{g};{b}")),
    }
    match style.bg {
        Color::Default => {}
        Color::Indexed(i @ 0..=7) => params.push((40 + u16::from(i)).to_string()),
        Color::Indexed(i @ 8..=15) => params.push((92 + u16::from(i)).to_string()),
        Color::Indexed(i) => params.push(format!("48;5;{i}")),
        Color::Rgb(r, g, b) => params.push(format!("48;2;{r};{g};{b}")),
    }
    format!("\x1b[{}m", params.join(";"))
}

/// What a cell shows: its text, or a space for a blank.
fn glyph(cell: &Cell) -> &str {
    if cell.contents().is_empty() {
        " "
    } else {
        cell.contents()
    }
}

/// Escape text for an XML (SVG) or HTML text node or attribute value.
///
/// Characters outside the XML 1.0 `Char` production — C0 controls other
/// than tab, LF and CR, and the noncharacters U+FFFE and U+FFFF — cannot be
/// written at all, escaped or not: one of them makes the whole SVG
/// ill-formed, and no parser opens it (#586). They reach here from a cell
/// or a window title, so each becomes U+FFFD, one character for one, which
/// keeps a cell one column wide. So do DEL and the C1 controls, which a title
/// can hold too: XML allows them and advises against them, and a terminal that
/// prints the file can act on them.
fn escape_xml(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}' => {
                out.push(char::REPLACEMENT_CHARACTER);
            }
            other => out.push(other),
        }
    }
}

/// One row as runs of consecutive cells sharing a style, wide
/// continuations folded into the cell before them: `(start col, width
/// in columns, style, text)`.
///
/// A stranded wide character is one blank in the text: it has one column,
/// and its glyph takes two in any font, so printing it pushed the rest of
/// its row a column right in the ANSI and HTML renderings (#781). The SVG
/// takes its text from [`text_pieces`] instead, which fits the glyph to the
/// one cell.
fn runs(screen: &Screen, row: u16) -> Vec<(u16, u16, Style, String)> {
    let mut runs: Vec<(u16, u16, Style, String)> = Vec::new();
    for col in 0..screen.cols() {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            if let Some(last) = runs.last_mut() {
                last.1 += 1;
            }
            continue;
        }
        let style = *cell.style();
        let text = if screen.stranded(row, col) {
            " "
        } else {
            glyph(cell)
        };
        match runs.last_mut() {
            Some(last) if last.2 == style => {
                last.1 += 1;
                last.3.push_str(text);
            }
            _ => runs.push((col, 1, style, text.to_owned())),
        }
    }
    runs
}

/// The text of one style run as the SVG draws it: `(start col, columns,
/// text)` for each stretch of the run's cells that are all one width.
///
/// A viewer lays a `<text>` out at its font's own advance: at 14 px that
/// is about 8.4 px or less for the fonts in the stack and 14 px for a CJK
/// fallback, and a cell is 9 px. So every piece is written with its length
/// in cells and the viewer fits the glyphs to it (#725). One fit spreads a
/// piece evenly, which puts each glyph on its cell only when they are all
/// as wide as each other: hence a piece per width, and a piece of its own
/// for a wide character a resize left without its second column, which is
/// a wide glyph in one cell.
///
/// Blanks at the end of the run draw nothing as text, since the background
/// `<rect>` is what paints them, and neither does a piece that is blank
/// throughout; both are left out. `keep_blanks` is for a run whose blanks
/// do draw: an underline or a strikethrough runs under them, and an
/// underlined empty form field is all blanks (#586).
fn text_pieces(
    screen: &Screen,
    row: u16,
    start: u16,
    cols: u16,
    keep_blanks: bool,
) -> Vec<(u16, u16, String)> {
    // Each cell that holds a glyph: its column, the columns it takes, and
    // whether the glyph is a wide one.
    let mut cells: Vec<(u16, u16, bool, &str)> = Vec::new();
    for col in start..start.saturating_add(cols) {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            if let Some(last) = cells.last_mut() {
                last.1 += 1;
            }
            continue;
        }
        cells.push((col, 1, cell.is_wide(), glyph(cell)));
    }
    let blank = |text: &str| text.chars().all(char::is_whitespace);
    if !keep_blanks {
        while cells.last().is_some_and(|cell| blank(cell.3)) {
            cells.pop();
        }
    }
    let mut pieces: Vec<(u16, u16, String)> = Vec::new();
    let mut width = None;
    for (col, columns, wide, text) in cells {
        match pieces.last_mut() {
            Some(last) if width == Some((wide, columns)) => {
                last.1 += columns;
                last.2.push_str(text);
            }
            _ => pieces.push((col, columns, text.to_owned())),
        }
        width = Some((wide, columns));
    }
    if !keep_blanks {
        pieces.retain(|piece| !blank(&piece.2));
    }
    pieces
}

/// [`Screen::to_ansi`].
pub(super) fn ansi(screen: &Screen) -> String {
    let mut out = String::new();
    for row in 0..screen.rows() {
        for (_, _, style, text) in runs(screen, row) {
            if !style.is_default() {
                out.push_str(&sgr(&style));
            }
            out.push_str(&text);
            if !style.is_default() {
                out.push_str("\x1b[0m");
            }
        }
        out.push('\n');
    }
    out
}

/// [`Screen::to_svg`].
pub(super) fn svg(screen: &Screen) -> String {
    const CELL_W: u32 = 9;
    // No more than a line character is high: 16 px at this size in
    // DejaVu Sans Mono, Menlo, Liberation Mono and Noto Sans Mono. In a
    // higher row, the sides of a box have a gap after each one.
    const CELL_H: u32 = 16;
    const BASELINE: u32 = 13;
    let width = u32::from(screen.cols()) * CELL_W;
    let height = u32::from(screen.rows()) * CELL_H;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" font-family=\"'JetBrains Mono', 'Fira Code', \
         Menlo, Consolas, 'DejaVu Sans Mono', monospace\" font-size=\"14\" \
         role=\"img\">"
    );
    // The accessible name, and the first child because that is where a
    // reader looks for it (#316). The size alone is a poor name but an
    // honest one; the application's own title is the better one when it
    // set one, and it is arbitrary text, so it is escaped like any cell.
    out.push_str("<title>");
    let mut name = format!("termlens screen, {}x{}", screen.cols(), screen.rows());
    if !screen.title().is_empty() {
        name.push_str(": ");
        name.push_str(screen.title());
    }
    escape_xml(&name, &mut out);
    out.push_str("</title>\n");
    let _ = writeln!(
        out,
        "<rect width=\"{width}\" height=\"{height}\" fill=\"{DEFAULT_BG}\"/>"
    );
    for row in 0..screen.rows() {
        let y = u32::from(row) * CELL_H;
        for (col, cols, style, _) in runs(screen, row) {
            let (fg, bg) = painted(&style);
            let x = u32::from(col) * CELL_W;
            if bg != DEFAULT_BG {
                let _ = writeln!(
                    out,
                    "<rect x=\"{x}\" y=\"{y}\" width=\"{}\" height=\"{CELL_H}\" fill=\"{bg}\"/>",
                    u32::from(cols) * CELL_W
                );
            }
            // Concealed text is blanks, as a terminal shows it.
            if style.conceal {
                continue;
            }
            let decorated = style.underline || style.strikethrough;
            for (col, cols, text) in text_pieces(screen, row, col, cols, decorated) {
                // The length is the piece's cells, and the glyphs are
                // fitted to it, not only spaced out over it: stretched
                // by the few percent their advance is short of the
                // cell, box-drawing characters go on meeting each other.
                let _ = write!(
                    out,
                    "<text x=\"{}\" y=\"{}\" textLength=\"{}\" \
                     lengthAdjust=\"spacingAndGlyphs\" fill=\"{fg}\" xml:space=\"preserve\"",
                    u32::from(col) * CELL_W,
                    y + BASELINE,
                    u32::from(cols) * CELL_W
                );
                if style.bold {
                    out.push_str(" font-weight=\"bold\"");
                }
                if style.italic {
                    out.push_str(" font-style=\"italic\"");
                }
                if style.dim {
                    out.push_str(" opacity=\"0.6\"");
                }
                let mut decoration = Vec::new();
                if style.underline {
                    decoration.push("underline");
                }
                if style.strikethrough {
                    decoration.push("line-through");
                }
                if !decoration.is_empty() {
                    let _ = write!(out, " text-decoration=\"{}\"", decoration.join(" "));
                }
                out.push('>');
                escape_xml(&text, &mut out);
                if style.blink {
                    // A hard toggle, not a fade, and the glyph alone:
                    // the background `<rect>` above is a sibling. An
                    // SMIL animation outranks the attribute it
                    // animates, so a dim blink carries dim's 0.6 in its
                    // values or it would animate back to full opacity.
                    let opacity = if style.dim { "0.6" } else { "1" };
                    let _ = write!(
                        out,
                        "<animate attributeName=\"opacity\" values=\"{opacity};0\" \
                         calcMode=\"discrete\" dur=\"1s\" repeatCount=\"indefinite\"/>"
                    );
                }
                out.push_str("</text>\n");
            }
        }
    }
    out.push_str("</svg>\n");
    out
}

/// [`Screen::to_html`].
pub(super) fn html(screen: &Screen) -> String {
    // The height of a line character, as in the SVG.
    let mut out = format!(
        "<pre style=\"background:{DEFAULT_BG};color:{DEFAULT_FG};font-family:monospace;\
         line-height:1.14;padding:8px\">"
    );
    if (0..screen.rows()).any(|row| runs(screen, row).iter().any(|(_, _, style, _)| style.blink)) {
        out.push_str(
            "<style>@keyframes termlens-blink{50%{color:transparent}}\
             @media(prefers-reduced-motion:reduce){\
             [style*=termlens-blink]{animation:none!important}}</style>",
        );
    }
    for row in 0..screen.rows() {
        for (_, cols, style, text) in runs(screen, row) {
            let shown: String = if style.conceal {
                " ".repeat(usize::from(cols))
            } else {
                text
            };
            if style.is_default() {
                escape_xml(&shown, &mut out);
                continue;
            }
            let (fg, bg) = painted(&style);
            // Dim fades the glyph and not the cell, as the SVG's text
            // opacity does over its `<rect>`: an `opacity` on the span
            // would fade the run's background with it (#645).
            let fg = if style.dim { dimmed(&fg, &bg) } else { fg };
            let mut css = format!("color:{fg};background:{bg}");
            if style.bold {
                css.push_str(";font-weight:bold");
            }
            if style.italic {
                css.push_str(";font-style:italic");
            }
            if style.blink {
                css.push_str(";animation:termlens-blink 1s step-end infinite");
            }
            // A concealed run's lines go with its text, as in the SVG,
            // which skips the run: xterm draws concealed cells with the
            // background as their foreground, and the underline and
            // strikethrough in the foreground.
            let mut decoration = Vec::new();
            if style.underline && !style.conceal {
                decoration.push("underline");
            }
            if style.strikethrough && !style.conceal {
                decoration.push("line-through");
            }
            if !decoration.is_empty() {
                let _ = write!(css, ";text-decoration:{}", decoration.join(" "));
            }
            let _ = write!(out, "<span style=\"{css}\">");
            escape_xml(&shown, &mut out);
            out.push_str("</span>");
        }
        out.push('\n');
    }
    out.push_str("</pre>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_is_xterms() {
        assert_eq!(palette(1), "#cd3131");
        assert_eq!(palette(16), "#000000");
        assert_eq!(palette(21), "#0000ff");
        assert_eq!(palette(196), "#ff0000");
        assert_eq!(palette(232), "#080808");
        assert_eq!(palette(255), "#eeeeee");
    }

    #[test]
    fn sgr_sets_the_style_from_a_reset() {
        let mut style = Style {
            bold: true,
            fg: Color::Indexed(1),
            bg: Color::Rgb(30, 30, 46),
            ..Style::default()
        };
        assert_eq!(sgr(&style), "\x1b[0;1;31;48;2;30;30;46m");
        style.fg = Color::Indexed(9);
        assert_eq!(sgr(&style), "\x1b[0;1;91;48;2;30;30;46m");
        style.fg = Color::Indexed(200);
        assert_eq!(sgr(&style), "\x1b[0;1;38;5;200;48;2;30;30;46m");
    }

    /// Conceal hides a run's lines with its text. xterm draws a concealed
    /// cell with the background as its foreground and draws the underline
    /// and the strikethrough in the foreground, and the SVG skips the
    /// run's text and the lines with it; the HTML drew them under blanks.
    #[test]
    fn a_concealed_run_draws_no_underline_or_strikethrough() {
        for attributes in ["underline", "strikethrough", "underline strikethrough"] {
            let screen = Screen::parse(&format!(
                "size: 8x1  cursor: 0,0\nsecret\n\nstyles:\n0: 0-5 {attributes} conceal\n"
            ))
            .unwrap();
            let html = screen.to_html();
            assert!(!html.contains("text-decoration"), "{attributes}: {html}");
            assert!(html.contains(">      </span>"), "{attributes}: {html}");
            let svg = screen.to_svg();
            assert!(!svg.contains("text-decoration"), "{attributes}: {svg}");
        }
        // Not concealed, the lines are drawn.
        let screen =
            Screen::parse("size: 8x1  cursor: 0,0\nsecret\n\nstyles:\n0: 0-5 underline\n").unwrap();
        assert!(screen.to_html().contains("text-decoration:underline"));
    }

    #[test]
    fn reduced_motion_outranks_the_runs_own_animation() {
        // The run's `animation` sits in its `style` attribute, which beats
        // a normal declaration from the style sheet: only `!important`
        // stops the blink for a reader who asked for reduced motion.
        let screen =
            Screen::parse("size: 10x1  cursor: 0,0\nBLINK here\n\nstyles:\n0: 0-4 blink\n")
                .unwrap();
        let html = screen.to_html();
        assert!(
            html.contains(
                "@media(prefers-reduced-motion:reduce)\
                 {[style*=termlens-blink]{animation:none!important}}"
            ),
            "{html}"
        );
    }
}
