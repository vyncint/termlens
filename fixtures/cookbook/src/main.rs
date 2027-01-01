//! termlens fixture: `myapp`, a small task list. It is the program that the
//! recipes in `docs/COOKBOOK.md` test and that the pictures in `docs/images`
//! show, so it is an ordinary ratatui application: it asks for the mouse and
//! for pastes in brackets, and it gives the terminal back when it ends, after
//! a crash too.
//!
//! Fixture rules: deterministic — it redraws only after an event. The one
//! exception is `--clock`, which is what the recipe about a clock is for.
//! `--miscount` is the mistake that `docs/WHEN-A-TEST-FAILS.md` shows.

use std::io::{self, stdout, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::crossterm::{execute, terminal};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListItem, ListState};
use ratatui::{DefaultTerminal, Frame};

const TASKS: [&str; 3] = ["Buy milk", "Call Ada", "Water the plants"];

struct Task {
    text: String,
    done: bool,
}

struct App {
    tasks: Vec<Task>,
    selected: usize,
    /// The text typed so far, while a new task is entered.
    new: Option<String>,
    /// Shows the time of day in the place of the number of open tasks.
    clock: bool,
    /// Counts the tasks that are done as open ones too.
    miscount: bool,
    /// Where the list was drawn, for a click.
    list: Rect,
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => run(""),
        [option @ ("--clock" | "--crash" | "--miscount")] => run(option),
        ["list"] => {
            for task in TASKS {
                println!("[ ] {task}");
            }
            println!("{} tasks", TASKS.len());
            Ok(())
        }
        ["login"] => login(),
        ["hello"] => hello(),
        // Where `hello` keeps the name, for what the page says goes wrong.
        ["--home"] => {
            println!("my home folder: {}", home_folder()?.display());
            Ok(())
        }
        _ => {
            eprintln!("myapp: unknown command: {}", args.join(" "));
            eprintln!("Try: myapp, myapp list, myapp login, myapp hello");
            std::process::exit(2);
        }
    }
}

/// Ask for a password without showing what is typed.
fn login() -> io::Result<()> {
    // Before the question: what is typed in between could be read.
    terminal::enable_raw_mode()?;
    print!("Password: ");
    stdout().flush()?;
    let mut password = String::new();
    loop {
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char(c) => password.push(c),
                KeyCode::Backspace => drop(password.pop()),
                KeyCode::Enter => break,
                _ => {}
            },
            _ => {}
        }
    }
    terminal::disable_raw_mode()?;
    println!();
    if password == "opensesame" {
        println!("Welcome!");
        Ok(())
    } else {
        println!("Wrong password.");
        std::process::exit(1);
    }
}

/// Ask for a name once, and remember it in the home folder.
fn hello() -> io::Result<()> {
    let file = home_folder()?.join(".myapp-name");
    if let Ok(name) = std::fs::read_to_string(&file) {
        println!("Welcome back, {name}!");
        return Ok(());
    }
    print!("Who are you? ");
    stdout().flush()?;
    let mut name = String::new();
    io::stdin().read_line(&mut name)?;
    let name = name.trim_end();
    std::fs::write(file, name)?;
    println!("Hello, {name}!");
    Ok(())
}

/// As most programs find it: by the variable, and else from the system.
fn home_folder() -> io::Result<PathBuf> {
    std::env::home_dir().ok_or_else(|| io::Error::other("there is no home folder"))
}

fn run(option: &str) -> io::Result<()> {
    // `ratatui::init` restores raw mode and the alternate screen after a
    // panic. What the program switches on itself, it has to switch off.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let _ = execute!(stdout(), DisableBracketedPaste, DisableMouseCapture);
        default(panic);
    }));
    let mut terminal = ratatui::init();
    execute!(stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    // Take in resizes from now on, before the first picture says "ready".
    event::poll(Duration::ZERO)?;

    let mut app = App {
        tasks: TASKS
            .map(|text| Task {
                text: text.to_owned(),
                done: false,
            })
            .into(),
        selected: 0,
        new: None,
        clock: option == "--clock",
        miscount: option == "--miscount",
        list: Rect::default(),
    };
    let result = app.run(&mut terminal, option == "--crash");
    execute!(stdout(), DisableBracketedPaste, DisableMouseCapture)?;
    ratatui::restore();
    result
}

impl App {
    fn run(&mut self, terminal: &mut DefaultTerminal, crash: bool) -> io::Result<()> {
        loop {
            terminal.draw(|frame| self.draw(frame))?;
            assert!(!crash, "the task file is damaged");
            // A program with a clock draws again although nothing happened.
            if self.clock && !event::poll(Duration::from_millis(50))? {
                continue;
            }
            if !self.on(event::read()?) {
                return Ok(());
            }
        }
    }

    /// Handle an event; `false` ends the program.
    fn on(&mut self, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if key.modifiers.contains(KeyModifiers::CONTROL) {
                    return key.code != KeyCode::Char('c');
                }
                if let Some(new) = &mut self.new {
                    match key.code {
                        KeyCode::Char(c) => new.push(c),
                        KeyCode::Backspace => drop(new.pop()),
                        KeyCode::Enter => self.add(),
                        KeyCode::Esc => self.new = None,
                        _ => {}
                    }
                    return true;
                }
                match key.code {
                    KeyCode::Char('q') => return false,
                    KeyCode::Char('a') => self.new = Some(String::new()),
                    KeyCode::Char('d') => {
                        let task = &mut self.tasks[self.selected];
                        task.done = !task.done;
                    }
                    KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                    KeyCode::Down => {
                        self.selected = (self.selected + 1).min(self.tasks.len() - 1);
                    }
                    _ => {}
                }
            }
            Event::Paste(text) => {
                if let Some(new) = &mut self.new {
                    new.push_str(text.lines().next().unwrap_or_default());
                }
            }
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                let row = usize::from(mouse.row.wrapping_sub(self.list.y));
                if self.list.contains((mouse.column, mouse.row).into()) && row < self.tasks.len() {
                    self.selected = row;
                }
            }
            _ => {}
        }
        true
    }

    fn add(&mut self) {
        let text = self.new.take().unwrap_or_default();
        if !text.is_empty() {
            self.tasks.push(Task { text, done: false });
            self.selected = self.tasks.len() - 1;
        }
    }

    fn draw(&mut self, frame: &mut Frame<'_>) {
        let [title, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        let is_open = |task: &&Task| !task.done || self.miscount;
        let open = self.tasks.iter().filter(is_open).count();
        frame.render_widget(Line::from("Tasks").cyan().bold(), title);
        let right = if self.clock {
            time_of_day()
        } else {
            format!("{open} open")
        };
        frame.render_widget(Line::from(right).alignment(Alignment::Right), title);

        // A narrow window has no room for a frame around the list.
        let wide = body.width >= 40;
        let block = if wide {
            Block::bordered()
        } else {
            Block::new()
        };
        self.list = block.inner(body);
        let items = self.tasks.iter().map(|task| {
            if task.done {
                ListItem::new(format!("{} (done)", task.text)).fg(Color::Green)
            } else {
                ListItem::new(task.text.as_str())
            }
        });
        let list = List::new(items)
            .block(block)
            .highlight_symbol("> ")
            .highlight_style(Style::new().reversed());
        let mut state = ListState::default().with_selected(Some(self.selected));
        frame.render_stateful_widget(list, body, &mut state);

        if let Some(new) = &self.new {
            let line = format!("New task: {new}");
            let column = bottom.x + u16::try_from(line.chars().count()).unwrap_or(u16::MAX);
            frame.render_widget(Line::from(line), bottom);
            frame.set_cursor_position((column.min(bottom.right() - 1), bottom.y));
        } else {
            let keys = if wide {
                "Up/Down move   a add   d done   q quit"
            } else {
                "a add   d done   q quit"
            };
            frame.render_widget(Line::from(keys), bottom);
        }
    }
}

/// The time of day in UTC, such as `12:34:56`.
fn time_of_day() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let seconds = now.map_or(0, |now| now.as_secs()) % 86_400;
    let (hours, minutes) = (seconds / 3_600, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
}
