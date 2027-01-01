//! What a test waits for in termlens: one step of it, one look at the
//! screen, one large paint, and output taken in (#1006, #1007).
//!
//! `tools/speed/run.sh` builds this against one version of termlens or
//! several and runs them in turn, so it uses nothing but the public API.
//! It is the test and the program under test in one: started as `program`,
//! it writes prepared output, one part of it for each key.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use termlens::Terminal;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// What one line of the table measures.
#[derive(Clone, Copy)]
enum Case {
    /// Send a key, wait for the picture that follows, read it.
    Step(Drawn),
    /// `Terminal::screen` after a change, without a wait.
    Look(Drawn),
    /// A wait through one paint of every cell, to a mark drawn behind it.
    Paint,
    /// Output that nobody looks at until it has ended.
    Intake(Output),
}

/// How much of the picture the program draws for a key.
#[derive(Clone, Copy)]
enum Drawn {
    TwoRows,
    Everything,
}

#[derive(Clone, Copy)]
enum Output {
    /// Lines of a build log.
    Text,
    /// A full picture with a new colour every few cells, again and again.
    Pictures,
}

const CASES: [(Case, u16, u16); 20] = {
    use Case::{Intake, Look, Paint, Step};
    use Drawn::{Everything, TwoRows};
    [
        (Step(TwoRows), 80, 24),
        (Step(Everything), 80, 24),
        (Step(TwoRows), 200, 60),
        (Step(Everything), 200, 60),
        (Step(TwoRows), 300, 100),
        (Step(Everything), 300, 100),
        (Look(TwoRows), 80, 24),
        (Look(Everything), 80, 24),
        (Look(TwoRows), 200, 60),
        (Look(Everything), 200, 60),
        (Look(TwoRows), 500, 500),
        (Look(Everything), 500, 500),
        (Look(TwoRows), 1000, 1000),
        (Look(Everything), 1000, 1000),
        (Paint, 80, 24),
        (Paint, 200, 60),
        (Paint, 500, 500),
        (Paint, 1000, 1000),
        (Intake(Output::Text), 80, 24),
        (Intake(Output::Pictures), 80, 24),
    ]
};

impl Case {
    fn name(self, cols: u16, rows: u16) -> String {
        let size = format!("{cols}x{rows}");
        let drawn = |drawn| match drawn {
            Drawn::TwoRows => "two rows change",
            Drawn::Everything => "everything is drawn again",
        };
        match self {
            Case::Step(what) => format!("step   {size:<9} ms    {}", drawn(what)),
            Case::Look(what) => format!("look   {size:<9} ms    {}", drawn(what)),
            Case::Paint => format!("paint  {size:<9} ms    every cell, then a mark"),
            Case::Intake(Output::Text) => format!("intake {size:<9} MB/s  lines of text"),
            Case::Intake(Output::Pictures) => format!("intake {size:<9} MB/s  coloured pictures"),
        }
    }

    /// The outputs of the program, one for each key.
    fn outputs(self, cols: u16, rows: u16) -> Vec<String> {
        let mut dice = Dice(0x7e57_1006);
        let mut frame = |n, drawn| frame(cols, rows, n, drawn, &mut dice);
        match self {
            Case::Step(drawn) => {
                let cells = usize::from(cols) * usize::from(rows);
                let steps = (400_000 / cells).clamp(12, 200);
                (0..=steps)
                    .map(|n| frame(n, if n == 0 { Drawn::Everything } else { drawn }))
                    .map(|frame| format!("\x1b[?2026h{frame}\x1b[?2026l"))
                    .collect()
            }
            // Not in synchronized updates: termlens looks at the end of each.
            Case::Look(drawn) => vec![frame(0, Drawn::Everything), frame(1, drawn)],
            Case::Paint => {
                let rows: Vec<String> = (0..rows)
                    .map(|row| words(&mut dice, usize::from(cols), usize::from(row)))
                    .collect();
                vec![format!("\x1b[H{}\x1b[Hpainted", rows.join("\r\n"))]
            }
            Case::Intake(output) => {
                let bytes = if cfg!(debug_assertions) { 2 } else { 16 } * 1_000_000;
                let mut all = String::with_capacity(bytes + 100_000);
                while all.len() < bytes {
                    match output {
                        Output::Text => {
                            let len = 20 + dice.roll(59);
                            all.push_str(&words(&mut dice, len, 0));
                            all.push_str("\r\n");
                        }
                        Output::Pictures => picture(&mut all, cols, rows, &mut dice),
                    }
                }
                vec![all]
            }
        }
    }

    /// One measurement, in the unit of [`name`](Self::name).
    fn measure(self, index: usize, cols: u16, rows: u16) -> Result<f64> {
        match self {
            Case::Step(_) => {
                let mut t = start(index, cols, rows)?;
                let steps = self.outputs(cols, rows).len() - 1;
                let mut began = 0.0;
                for n in 0..=steps {
                    if n == 1 {
                        // The first draws everything, whatever the others do.
                        began = now()?;
                    }
                    let wanted = mark(n);
                    t.send_str("x")?;
                    t.wait_until(|s| s.contains(&wanted))?;
                    assert!(t.screen().contains(&wanted));
                }
                Ok((now()? - began) / steps as f64)
            }
            Case::Look(_) => {
                let mut took = Vec::new();
                // On a large screen one is long enough to be exact.
                let looks = if cols > 300 { 1 } else { 5 };
                for _ in 0..looks {
                    let mut t = start(index, cols, rows)?;
                    t.send_str("x")?;
                    t.wait_until(|s| s.contains(&mark(0)))?;
                    // The program ends behind its second frame, and the wait
                    // for that reads all of it and looks at nothing.
                    t.send_str("x")?;
                    t.wait_exit()?;
                    // Work of this thread alone, too short to be told by what
                    // `cpu` reads.
                    let began = Instant::now();
                    let screen = t.screen();
                    took.push(began.elapsed().as_secs_f64() * 1e3);
                    assert!(screen.contains(&mark(1)));
                }
                Ok(median(took))
            }
            Case::Paint => {
                let mut t = start(index, cols, rows)?;
                let began = now()?;
                t.send_str("x")?;
                t.wait_until(|s| s.contains("painted"))?;
                Ok(now()? - began)
            }
            Case::Intake(_) => {
                let bytes = self.outputs(cols, rows)[0].len() as f64;
                let mut t = start(index, cols, rows)?;
                let began = now()?;
                t.send_str("x")?;
                // This wait does not look at the screen until the program has
                // been silent for so long.
                t.wait_idle(Duration::from_millis(300))?;
                let mut took = now()? - began;
                if !cpu() {
                    // The program knows how long it had to wait.
                    took = t.screen().row_text(0).trim().parse()?;
                }
                Ok(bytes / 1e3 / took)
            }
        }
    }
}

/// Whether to tell the time that the test's threads had a processor, and not
/// the time that went by: other work on the machine disturbs it less.
fn cpu() -> bool {
    std::env::var_os("SPEED_CPU").is_some()
}

/// The milliseconds since some moment, of a clock or of the processors
/// ([`cpu`]), which Linux alone tells.
fn now() -> Result<f64> {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    if !cpu() {
        return Ok(BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64() * 1e3);
    }
    let mut nanoseconds = 0.0;
    for thread in std::fs::read_dir("/proc/self/task")? {
        let said = std::fs::read_to_string(thread?.path().join("schedstat"))?;
        nanoseconds += said.split(' ').next().unwrap_or("").parse::<f64>()?;
    }
    Ok(nanoseconds / 1e6)
}

/// The program of case `index`, started and ready for its first key.
fn start(index: usize, cols: u16, rows: u16) -> Result<Terminal> {
    let mut t = Terminal::builder()
        .size(cols, rows)
        .timeout(Duration::from_secs(120))
        .args(["-c", "stty raw -echo; exec \"$@\"", "sh"])
        .arg(std::env::current_exe()?)
        .args(["program", &index.to_string()])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("ready"))?;
    Ok(t)
}

/// What [`start`] started: an output for each key, in one write each. Behind
/// the output that is measured by itself it says how long that took.
fn program(index: usize) -> Result<()> {
    let (case, cols, rows) = CASES[index];
    let outputs = case.outputs(cols, rows);
    let mut tty = std::fs::File::options().write(true).open("/dev/tty")?;
    let mut key = [0];
    tty.write_all(b"ready")?;
    for output in outputs {
        std::io::stdin().read_exact(&mut key)?;
        let began = Instant::now();
        tty.write_all(output.as_bytes())?;
        if matches!(case, Case::Intake(_)) {
            // The answer to this question comes when all before it is taken in.
            tty.write_all(b"\x1b[6n")?;
            while key != *b"R" {
                std::io::stdin().read_exact(&mut key)?;
            }
            let took = began.elapsed().as_secs_f64() * 1e3;
            write!(tty, "\x1b[0m\x1b[H\x1b[2J{took:.3}")?;
        }
    }
    if !matches!(case, Case::Look(_)) {
        // The thread that reads the output ends with this program, and `now`
        // asks the threads that are there.
        std::io::stdin().read_exact(&mut key)?;
    }
    Ok(())
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

/// What frame `n` shows and no other frame does.
fn mark(n: usize) -> String {
    format!("step {n:05}")
}

/// `len` columns of words, as a log has them.
fn words(dice: &mut Dice, len: usize, first: usize) -> String {
    const WORDS: [&str; 12] = [
        "Compiling",
        "termlens",
        "v0.12.0",
        "warning:",
        "unused",
        "variable",
        "src/main.rs:42:7",
        "ok",
        "running",
        "tests",
        "0",
        "failed;",
    ];
    let mut line = format!("{first:>4} ");
    while line.len() < len {
        line.push_str(WORDS[dice.roll(WORDS.len())]);
        line.push(' ');
    }
    line.truncate(len);
    line
}

/// A frame as many programs draw it: a box, a list with a selected line, some
/// colour, and a mark. Or two lines of it.
fn frame(cols: u16, rows: u16, n: usize, drawn: Drawn, dice: &mut Dice) -> String {
    let mut out = String::new();
    let width = usize::from(cols) - 2;
    match drawn {
        Drawn::Everything => {
            let line = "\u{2500}".repeat(width);
            let _ = write!(out, "\x1b[H\u{250c}{line}\u{2510}");
            for row in 2..usize::from(rows) {
                let selected = if row == 3 + n % 10 { "\x1b[7m" } else { "" };
                let text = words(dice, width, row);
                let colour = 31 + row % 6;
                let _ = write!(
                    out,
                    "\x1b[{row};1H\u{2502}{selected}\x1b[{colour}m{text}\x1b[0m\u{2502}"
                );
            }
            let _ = write!(out, "\x1b[{rows};1H\u{2514}{line}\u{2518}");
        }
        Drawn::TwoRows => {
            let _ = write!(out, "\x1b[4;3H\x1b[7m item {n:<6} \x1b[0m");
        }
    }
    let _ = write!(out, "\x1b[2;30H{}", mark(n));
    out
}

/// A whole picture in 24-bit colours, a new pair of them every few cells.
fn picture(out: &mut String, cols: u16, rows: u16, dice: &mut Dice) {
    for row in 1..=rows {
        let _ = write!(out, "\x1b[{row};1H");
        let mut left = usize::from(cols);
        while left > 0 {
            let len = (1 + dice.roll(8)).min(left);
            let (a, b) = (dice.roll(256), dice.roll(256));
            let _ = write!(
                out,
                "\x1b[38;2;{a};{b};200m\x1b[48;2;20;{};{}m{}",
                b / 2,
                a / 4,
                &"abcdefgh"[..len]
            );
            left -= len;
        }
    }
    out.push_str("\x1b[0m");
}

fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

/// A figure with the digits that mean something.
fn short(figure: f64) -> String {
    let digits = match figure {
        ..10.0 => 2,
        ..100.0 => 1,
        _ => 0,
    };
    format!("{figure:.digits$}")
}

/// Run each of `programs`, as `(name, path)`, `runs` times in turn, and
/// print the median of each case with the lowest and the highest.
fn table(runs: usize, only: &str, programs: &[(String, String)]) -> Result<()> {
    let build = if cfg!(debug_assertions) {
        "as `cargo test` builds it"
    } else {
        "optimized"
    };
    let time = if cpu() { "processor time, " } else { "" };
    println!("termlens {build}, {time}median of {runs} runs (lowest to highest)\n");
    print!("{:<52}", "");
    for (name, _) in programs {
        print!("  {name:<22}");
    }
    println!();
    for (index, (case, cols, rows)) in CASES.into_iter().enumerate() {
        let name = case.name(cols, rows);
        if !name.contains(only) {
            continue;
        }
        let mut took = vec![Vec::new(); programs.len()];
        for _ in 0..runs {
            for ((_, path), took) in programs.iter().zip(&mut took) {
                let run = Command::new(path)
                    .args(["measure", &index.to_string()])
                    .output()?;
                let said = String::from_utf8_lossy(&run.stdout);
                let value = said.trim().parse().map_err(|_| {
                    format!("{path}: {name}: {}", String::from_utf8_lossy(&run.stderr))
                })?;
                took.push(value);
            }
        }
        print!("{name:<52}");
        for mut took in took {
            took.sort_by(f64::total_cmp);
            let range = format!("({} to {})", short(took[0]), short(took[took.len() - 1]));
            print!("  {:<5} {range:<16}", short(median(took)));
        }
        println!();
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let case = || -> Result<usize> { Ok(args.get(1).ok_or("which case?")?.parse()?) };
    match args.first().map(String::as_str) {
        Some("program") => program(case()?),
        Some("measure") => {
            let index = case()?;
            let (case, cols, rows) = CASES[index];
            println!("{}", case.measure(index, cols, rows)?);
            Ok(())
        }
        Some("table") => {
            let (Some(runs), Some(only)) = (args.get(1), args.get(2)) else {
                return Err("table RUNS ONLY [NAME PATH]...".into());
            };
            let programs: Vec<(String, String)> = args[3..]
                .chunks_exact(2)
                .map(|pair| (pair[0].clone(), pair[1].clone()))
                .collect();
            table(runs.parse()?, only, &programs)
        }
        _ => Err("use tools/speed/run.sh".into()),
    }
}
