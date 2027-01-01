//! termlens fixture: a minimal "form" that proves `send()` + `wait_until`
//! round-trips. It echoes printable characters into an input line, names the
//! last key it decoded (stable custom format, independent of crossterm's
//! `Debug`), and reports submitted lines.
//!
//! Exit codes: 0 on Esc, 42 on Ctrl-X (exercises exit-status plumbing).
//!
//! Every redraw is bracketed in a DEC 2026 synchronized update, so this
//! fixture also exercises `wait_frame`. F2 triggers a deliberately *torn*
//! draw — half a row, a real 150ms pause, then the rest, all inside one
//! synchronized update — to prove `wait_frame` never observes the tear.
//! That sleep is the only nondeterminism in any fixture, and it affects
//! timing only, never content.
//!
//! With `--mouse` it says below the form whether it has the mouse on and
//! lists every mouse event since the start. F3 switches the mouse off then,
//! and F4 ends the program as a crash does: with the terminal as it is.
//!
//! With `--recent` it says below the form what the last two events were, and
//! Esc is a key like any other. Ctrl-X ends it then.
//!
//! Fixture rules: deterministic — redraws only in response to input.

use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::style::Print;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, Clear, ClearType,
    EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};

struct App {
    input: String,
    last: String,
    submitted: String,
    /// A window starts focused, which is why the *unfocused* branch is the
    /// one that needs an event to become reachable.
    focused: bool,
    /// With `--mouse` only.
    mouse: Option<Mouse>,
    /// With `--recent` only: the event before `last`.
    before: Option<String>,
}

impl App {
    /// Takes note of an event, in the words that the form shows.
    fn heard(&mut self, event: String) {
        let last = std::mem::replace(&mut self.last, event);
        if let Some(before) = &mut self.before {
            *before = last;
        }
    }
}

struct Mouse {
    on: bool,
    /// Every event so far, each with a space before it.
    heard: String,
}

impl Default for App {
    fn default() -> Self {
        Self {
            input: String::new(),
            last: String::new(),
            submitted: String::new(),
            focused: true,
            mouse: None,
            before: None,
        }
    }
}

/// Stable one-token description of a mouse event, with the same
/// `ctrl+alt+shift+` prefix order keys use — so a modified wheel notch reads
/// `mouse:ctrl+scrollup:3,2` and an unmodified one exactly as before.
fn describe_mouse(mouse: &MouseEvent) -> Option<String> {
    let kind = match mouse.kind {
        MouseEventKind::Down(_) => "down",
        MouseEventKind::Up(_) => "up",
        MouseEventKind::Drag(_) => "drag",
        MouseEventKind::Moved => "moved",
        MouseEventKind::ScrollUp => "scrollup",
        MouseEventKind::ScrollDown => "scrolldown",
        _ => return None,
    };
    let prefix = modifier_prefix(mouse.modifiers);
    Some(format!(
        "mouse:{prefix}{kind}:{},{}",
        mouse.column, mouse.row
    ))
}

/// The same with the button, for the list of `--mouse`:
/// `down:left:10,5`.
fn heard(mouse: &MouseEvent) -> Option<String> {
    let description = describe_mouse(mouse)?;
    let (MouseEventKind::Down(button) | MouseEventKind::Up(button) | MouseEventKind::Drag(button)) =
        mouse.kind
    else {
        return Some(description);
    };
    let name = match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    };
    let (kind, at) = description.rsplit_once(':')?;
    Some(format!("{kind}:{name}:{at}"))
}

/// `ctrl+alt+shift+`, for whichever of the three are held.
fn modifier_prefix(modifiers: KeyModifiers) -> String {
    let mut prefix = String::new();
    for (on, name) in [
        (modifiers.contains(KeyModifiers::CONTROL), "ctrl+"),
        (modifiers.contains(KeyModifiers::ALT), "alt+"),
        (modifiers.contains(KeyModifiers::SHIFT), "shift+"),
    ] {
        if on {
            prefix.push_str(name);
        }
    }
    prefix
}

/// Stable, greppable one-token description of a key event.
fn describe(key: &KeyEvent) -> String {
    if let KeyCode::Char(c) = key.code {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return format!("ctrl:{c}");
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return format!("alt:{c}");
        }
        return format!("char:{c}");
    }
    // Special keys: stable "ctrl+alt+shift+name" prefix order. BackTab
    // inherently carries SHIFT; keep its historical bare name.
    let prefix = if key.code == KeyCode::BackTab {
        String::new()
    } else {
        modifier_prefix(key.modifiers)
    };
    let name: String = match key.code {
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => "backtab".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::F(n) => format!("f:{n}"),
        other => format!("unknown:{other:?}"),
    };
    format!("{prefix}{name}")
}

fn draw(out: &mut impl Write, app: &App) -> io::Result<()> {
    queue!(out, BeginSynchronizedUpdate)?;
    let mut lines = vec![
        "form-echo ready".to_string(),
        format!("input: {}", app.input),
        format!("last: {}", app.last),
        format!(
            "window: {}",
            if app.focused { "focused" } else { "unfocused" }
        ),
        format!("submitted: {}", app.submitted),
    ];
    if let Some(mouse) = &app.mouse {
        lines.push(format!("mouse: {}", if mouse.on { "on" } else { "off" }));
        lines.push(format!("heard:{}", mouse.heard));
    }
    if let Some(before) = &app.before {
        lines.push(format!("recent: {before} {}", app.last));
    }
    for (row, line) in lines.iter().enumerate() {
        queue!(
            out,
            MoveTo(0, u16::try_from(row).unwrap()),
            Clear(ClearType::CurrentLine),
            Print(line)
        )?;
    }
    queue!(out, EndSynchronizedUpdate)?;
    out.flush()
}

/// Half a frame, a real pause, then the rest — inside ONE synchronized
/// update. An unsynchronized observer sees the tear; `wait_frame` must not.
fn draw_torn(out: &mut impl Write) -> io::Result<()> {
    queue!(
        out,
        BeginSynchronizedUpdate,
        MoveTo(0, 5),
        Clear(ClearType::CurrentLine),
        Print("torn: left")
    )?;
    out.flush()?;
    std::thread::sleep(std::time::Duration::from_millis(150));
    queue!(out, MoveTo(10, 5), Print(" right"), EndSynchronizedUpdate)?;
    out.flush()
}

fn cleanup(out: &mut impl Write) -> io::Result<()> {
    execute!(
        out,
        DisableBracketedPaste,
        DisableFocusChange,
        DisableMouseCapture,
        Show,
        LeaveAlternateScreen
    )?;
    disable_raw_mode()
}

fn main() -> io::Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(
        out,
        EnterAlternateScreen,
        Hide,
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange
    )?;

    // Initialize crossterm's event source (which registers the SIGWINCH
    // listener) BEFORE the first draw, for the reason `resize-echo` already
    // does it: a test synchronizes on the first drawn frame and then
    // resizes, and a SIGWINCH landing between that draw and the first
    // `event::read()` is silently lost — SIGWINCH's default disposition is
    // ignore, so nothing queues it and the acknowledgement never comes
    // (#292). A fixture must not announce that it is ready before it can
    // actually receive what a test is about to send it.
    let _ = event::poll(std::time::Duration::from_secs(0))?;

    let mut app = App::default();
    if std::env::args().any(|arg| arg == "--mouse") {
        app.mouse = Some(Mouse {
            on: true,
            heard: String::new(),
        });
    }
    if std::env::args().any(|arg| arg == "--recent") {
        app.before = Some(String::new());
    }
    draw(&mut out, &app)?;

    loop {
        let key = match event::read()? {
            Event::Key(key) => key,
            Event::Paste(text) => {
                app.heard(format!("paste:{}", text.chars().count()));
                app.input.push_str(&text);
                draw(&mut out, &app)?;
                continue;
            }
            Event::Mouse(mouse) => {
                if let Some(description) = describe_mouse(&mouse) {
                    app.heard(description);
                    if let (Some(all), Some(one)) = (&mut app.mouse, heard(&mouse)) {
                        all.heard.push(' ');
                        all.heard.push_str(one.trim_start_matches("mouse:"));
                    }
                    draw(&mut out, &app)?;
                }
                continue;
            }
            // A real TUI dims its chrome when the window loses focus. This
            // one names the state instead, so a test can assert on either
            // branch — the point being that without focus delivery only one
            // of the two is ever reachable.
            Event::FocusGained => {
                app.focused = true;
                app.heard("focus:gained".to_owned());
                draw(&mut out, &app)?;
                continue;
            }
            Event::FocusLost => {
                app.focused = false;
                app.heard("focus:lost".to_owned());
                draw(&mut out, &app)?;
                continue;
            }
            // Acknowledge a resize on the `last:` line, so a test that resizes
            // can wait for the application to have handled the SIGWINCH before
            // sending it anything else. Not decoration: a keystroke arriving
            // in the same instant as the SIGWINCH can be lost by crossterm's
            // event reader (see `Terminal::resize`), so a test with nothing
            // to wait for between the two is a race.
            Event::Resize(cols, rows) => {
                app.heard(format!("resize:{cols}x{rows}"));
                draw(&mut out, &app)?;
                continue;
            }
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('x') {
            cleanup(&mut out)?;
            std::process::exit(42);
        }

        if key.code == KeyCode::F(2) {
            draw_torn(&mut out)?;
            continue;
        }

        if let Some(mouse) = &mut app.mouse {
            match key.code {
                KeyCode::F(3) => {
                    execute!(out, DisableMouseCapture)?;
                    mouse.on = false;
                }
                KeyCode::F(4) => std::process::exit(101),
                _ => {}
            }
        }

        match key.code {
            KeyCode::Esc if app.before.is_none() => break,
            KeyCode::Enter => {
                app.submitted = std::mem::take(&mut app.input);
            }
            KeyCode::Backspace => {
                app.input.pop();
            }
            KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                app.input.push(c);
            }
            _ => {}
        }
        app.heard(describe(&key));
        draw(&mut out, &app)?;
    }

    cleanup(&mut out)?;
    Ok(())
}
