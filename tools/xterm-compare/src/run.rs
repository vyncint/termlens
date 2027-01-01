//! The command: which streams are compared, by how many at a time, and what
//! is printed.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use crate::check::{examine, still_there, Entry, Explained, Finding, Terminals, Verdict};
use crate::collect::collect;
use crate::generate::{Generator, Size};
use crate::known::{self, Known};
use crate::lens::Lens;
use crate::picture::Picture;
use crate::relay;
use crate::stream::Stream;
use crate::table::tables;
use crate::xterm::Xterm;

const USAGE: &str = "\
usage: xterm-compare [OPTION]...

Writes the same output to a real xterm and to termlens, and compares the two
screens. Without an option it does what CI does: every known difference, each
sequence by itself, the output that this repository's tests write, and random
streams of fixed seeds.

  --seed N         the first seed of the random streams (1)
  --seeds N        how many seeds (1)
  --streams N      how many random streams for each seed (5000)
  --minutes N      random streams alone, one seed after another, for so long
  --stream TEXT    this stream alone, in the escapes of printf, with both screens
  --number N       the random stream that --seed and this number give, alone
  --size CxR       the screen for --stream (20x6)
  --termlens-only  with --stream or --number, and without an xterm
  --workers N      how many xterms at a time (one for each processor)
  --at-most N      stop after so many new differences (25)
  --known-only     the known differences alone: whether each is still true
  --known FILE     another list of them than known-differences.txt
  --show-known     print each stream that the list explains, and what differs

It ends with 0 when nothing differs but what known-differences.txt lists, with
1 when something else does or an entry there is no longer true, and with 2 when
it could not compare.
";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    seed: u64,
    seeds: u64,
    streams: u64,
    minutes: Option<u64>,
    stream: Option<String>,
    number: Option<u64>,
    size: Option<Size>,
    termlens_only: bool,
    workers: usize,
    at_most: usize,
    known: Option<PathBuf>,
    known_only: bool,
    show_known: bool,
}

impl Options {
    fn read(mut words: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut out = Self {
            seed: 1,
            seeds: 1,
            streams: 5000,
            minutes: None,
            stream: None,
            number: None,
            size: None,
            termlens_only: false,
            workers: std::thread::available_parallelism().map_or(1, usize::from),
            at_most: 25,
            known: None,
            known_only: false,
            show_known: false,
        };
        while let Some(word) = words.next() {
            let mut value = || words.next().ok_or_else(|| format!("{word} needs a value"));
            let number = |text: String| {
                text.parse::<u64>()
                    .map_err(|_| format!("{word}: `{text}` is no number"))
            };
            match word.as_str() {
                "--seed" => out.seed = number(value()?)?,
                "--seeds" => out.seeds = number(value()?)?,
                "--streams" => out.streams = number(value()?)?,
                "--minutes" => out.minutes = Some(number(value()?)?),
                "--stream" => out.stream = Some(value()?),
                "--number" => out.number = Some(number(value()?)?),
                "--size" => out.size = Some(value()?.parse()?),
                "--known" => out.known = Some(value()?.into()),
                "--known-only" => out.known_only = true,
                "--show-known" => out.show_known = true,
                "--termlens-only" => out.termlens_only = true,
                "--workers" => {
                    out.workers = usize::try_from(number(value()?)?)
                        .ok()
                        .filter(|n| (1..=64).contains(n))
                        .ok_or("--workers takes 1 to 64")?;
                }
                "--at-most" => {
                    out.at_most =
                        usize::try_from(number(value()?)?).map_err(|_| "--at-most is too large")?;
                }
                _ => return Err(format!("no option `{word}`")),
            }
        }
        if out.termlens_only && out.stream.is_none() && out.number.is_none() {
            return Err("--termlens-only goes with --stream or --number".to_owned());
        }
        Ok(out)
    }
}

pub(crate) fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["--relay", socket] => relay::run(Path::new(socket)).map(|()| true),
        ["--printer", socket] => relay::printer(Path::new(socket)).map(|()| true),
        ["-h" | "--help"] => {
            print!("{USAGE}");
            Ok(true)
        }
        words => match Options::read(words.iter().map(|w| (*w).to_owned())) {
            Ok(options) => command(&options),
            Err(says) => Err(io::Error::other(format!("{says}\n\n{USAGE}"))),
        },
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("xterm-compare: {e}");
            ExitCode::from(2)
        }
    }
}

/// Where the sockets are, for as long as this lives.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("xterm-compare-{}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a stream is written to when nothing else is said.
const SMALL: Size = Size { cols: 20, rows: 6 };

/// How many xterms one worker keeps, each of another size. The streams take
/// four sizes in turn, and a saved screen can have any.
const KEPT: usize = 5;

/// termlens, and an xterm of each size that was asked for.
struct Real {
    itself: PathBuf,
    folder: PathBuf,
    name: String,
    lens: Lens,
    /// The one that was used last is the last.
    xterms: Vec<(Size, Xterm)>,
}

impl Real {
    fn new(folder: &Path, name: &str) -> io::Result<Self> {
        let itself = std::env::current_exe()?;
        Ok(Self {
            lens: Lens::new(&itself, folder, name)?,
            itself,
            folder: folder.to_owned(),
            name: name.to_owned(),
            xterms: Vec::new(),
        })
    }

    fn xterm(&mut self, size: Size) -> io::Result<Xterm> {
        if let Some(at) = self.xterms.iter().position(|(s, _)| *s == size) {
            return Ok(self.xterms.remove(at).1);
        }
        if self.xterms.len() >= KEPT {
            self.xterms.remove(0);
        }
        Xterm::start(&self.itself, &self.folder, &self.name, size)
    }
}

impl Terminals for Real {
    fn show(&mut self, stream: &Stream, size: Size) -> io::Result<Option<(Picture, Picture)>> {
        let seen = self.lens.show(stream, size)?;
        if !seen.unsupported.is_empty() {
            return Ok(None);
        }
        // Out of the list while it is asked: one that did not answer is not
        // asked again.
        let mut xterm = self.xterm(size)?;
        let picture = xterm.show(stream).map_err(|e| {
            let stream = stream.quoted();
            io::Error::new(e.kind(), format!("after '{stream}' on {size}: {e}"))
        })?;
        self.xterms.push((size, xterm));
        Ok(Some((picture, seen.picture)))
    }

    fn renew(&mut self) {
        self.xterms.clear();
    }
}

/// One thing for a worker to do.
enum Job {
    /// An entry of the list, which must still be true.
    Known(usize),
    Stream {
        from: String,
        stream: Stream,
        size: Size,
    },
    Random {
        seed: u64,
        number: u64,
    },
}

enum Outcome {
    StillThere,
    /// An entry of the list that is not true, or was not compared.
    NotTrue(usize, Entry),
    Examined {
        from: String,
        verdict: Verdict,
        took: Duration,
    },
    Failed {
        from: String,
        says: String,
    },
}

fn command(options: &Options) -> io::Result<bool> {
    let known = match &options.known {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|list| known::read(&list))
            .map_err(|says| io::Error::other(format!("{}: {says}", path.display()))),
        None => known::read(crate::KNOWN_DIFFERENCES)
            .map_err(|says| io::Error::other(format!("known-differences.txt: {says}"))),
    }?;
    let folder = Folder::new()?;
    if let Some(text) = &options.stream {
        let stream = Stream::read(text).map_err(io::Error::other)?;
        return one(
            options,
            &stream,
            options.size.unwrap_or(SMALL),
            &known,
            &folder.0,
        );
    }
    let lens = Lens::new(&std::env::current_exe()?, &folder.0, "words")?;
    let generator = Generator::new(|word| {
        lens.show(word, SMALL)
            .map(|seen| seen.unsupported.is_empty())
    })?;
    if let Some(number) = options.number {
        let (stream, size) = generator.stream(options.seed, number);
        return one(options, &stream, size, &known, &folder.0);
    }

    let began = Instant::now();
    let left_out = generator.left_out();
    println!(
        "{} words that termlens does not carry out are left out: {}",
        left_out.len(),
        left_out.join(" ")
    );
    let listed = (0..known.len()).map(Job::Known);
    let mut jobs: Box<dyn Iterator<Item = Job> + Send> = if options.known_only {
        Box::new(listed)
    } else if let Some(minutes) = options.minutes {
        let until = began + Duration::from_secs(60 * minutes);
        let streams = options.streams;
        let first = options.seed;
        Box::new(
            (first..)
                .flat_map(move |seed| (0..streams).map(move |number| Job::Random { seed, number }))
                .take_while(move |_| Instant::now() < until),
        )
    } else {
        let (tables, collected) = (tables(), collect(crate::repository())?);
        let (streams, seed) = (options.streams, options.seed);
        println!(
            "{} known differences, {} streams of the tables, {} of this repository, and {streams} \
             random ones from each of {} seed(s)",
            known.len(),
            tables.len(),
            collected.len(),
            options.seeds
        );
        Box::new(
            listed
                .chain(tables.into_iter().chain(collected).map(|c| Job::Stream {
                    from: c.from,
                    stream: c.stream,
                    size: c.size,
                }))
                .chain((seed..seed + options.seeds).flat_map(move |seed| {
                    (0..streams).map(move |number| Job::Random { seed, number })
                })),
        )
    };

    let mut report = Report::new(&known, options.show_known, began);
    let next = Mutex::new(&mut jobs);
    let (sender, outcomes) = mpsc::channel();
    std::thread::scope(|scope| {
        for worker in 0..options.workers {
            let sender = sender.clone();
            let (next, known, generator, folder) = (&next, &known, &generator, &folder.0);
            scope.spawn(move || {
                let mut real = match Real::new(folder, &worker.to_string()) {
                    Ok(real) => real,
                    Err(e) => {
                        let _ = sender.send(Outcome::Failed {
                            from: "the start".to_owned(),
                            says: e.to_string(),
                        });
                        return;
                    }
                };
                loop {
                    let job = next.lock().ok().and_then(|mut jobs| jobs.next());
                    let Some(job) = job else { return };
                    if sender.send(work(&mut real, known, generator, job)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(sender);
        for outcome in outcomes {
            report.take(outcome);
            if report.failed >= MOST_FAILURES {
                // The workers end at their next job.
                break;
            }
            if report.new.len() >= options.at_most {
                println!(
                    "\nStopped here: new differences so far: {}. The rest is not looked at, and \
                     most of it may have one cause.",
                    report.new.len()
                );
                break;
            }
        }
    });
    report.end()
}

/// After so many streams without an answer the rest would give none either.
const MOST_FAILURES: u32 = 5;

fn work(real: &mut Real, known: &[Known], generator: &Generator, job: Job) -> Outcome {
    let (from, stream, size) = match job {
        Job::Known(at) => {
            let entry = &known[at];
            return match twice(real, |real| still_there(real, entry)) {
                Ok(Entry::True) => Outcome::StillThere,
                Ok(now) => Outcome::NotTrue(at, now),
                Err(e) => Outcome::Failed {
                    from: format!("the known difference [{}]", entry.name),
                    says: e.to_string(),
                },
            };
        }
        Job::Stream { from, stream, size } => (from, stream, size),
        Job::Random { seed, number } => {
            let (stream, size) = generator.stream(seed, number);
            (format!("--seed {seed} --number {number}"), stream, size)
        }
    };
    let began = Instant::now();
    match twice(real, |real| examine(real, known, &stream, size)) {
        Ok(verdict) => Outcome::Examined {
            from,
            verdict,
            took: began.elapsed(),
        },
        Err(e) => Outcome::Failed {
            from: format!("{from}, {size}: '{}'", stream.quoted()),
            says: e.to_string(),
        },
    }
}

/// Once more with a new xterm, when one did not answer.
fn twice<T>(real: &mut Real, run: impl Fn(&mut Real) -> io::Result<T>) -> io::Result<T> {
    run(real).or_else(|e| {
        println!("Once more with a new xterm, because of this: {e}");
        real.renew();
        run(real)
    })
}

/// One stream alone, with both screens.
fn one(
    options: &Options,
    stream: &Stream,
    size: Size,
    known: &[Known],
    folder: &Path,
) -> io::Result<bool> {
    println!("{size}: '{}'", stream.quoted());
    let mut real = Real::new(folder, "one")?;
    if options.termlens_only {
        let seen = real.lens.show(stream, size)?;
        print!("{}", seen.picture.drawn("termlens"));
        for sequence in seen.unsupported {
            println!("termlens does not carry out {sequence}");
        }
        return Ok(seen.picture.panicked.is_none());
    }
    let Some((xterm, termlens)) = real.show(stream, size)? else {
        let seen = real.lens.show(stream, size)?;
        println!("termlens does not carry out {}", seen.unsupported.join(" "));
        return Ok(true);
    };
    print!("{}{}", xterm.drawn("xterm"), termlens.drawn("termlens"));
    for difference in xterm.differences(&termlens) {
        println!("{}: {}", difference.part.name(), difference.says);
    }
    match examine(&mut real, known, stream, size)? {
        Verdict::New(found) => {
            print!("\nA NEW DIFFERENCE\n{}", told(&found));
            Ok(false)
        }
        Verdict::Known(causes) => {
            for cause in causes {
                let entry = &known[cause.entry];
                println!("known: [{}] {}", entry.name, entry.why);
            }
            Ok(true)
        }
        Verdict::Unsteady(..) => {
            println!("they differed once, and then no more");
            Ok(false)
        }
        Verdict::Same | Verdict::LeftOut => {
            println!("both show the same");
            Ok(true)
        }
    }
}

/// So many sentences say what one stream is about.
const MOST_LINES: usize = 8;

/// What differs, the stream that shows it, and both screens.
fn told(found: &Finding) -> String {
    let quoted = found.stream.quoted();
    let mut out = String::new();
    for difference in found.differences.iter().take(MOST_LINES) {
        out.push_str(&format!(
            "  {}: {}\n",
            difference.part.name(),
            difference.says
        ));
    }
    if found.differences.len() > MOST_LINES {
        let more = found.differences.len() - MOST_LINES;
        out.push_str(&format!("  and {more} more\n"));
    }
    out.push_str(&format!(
        "  the shortest stream that shows it, on {} cells:\n    printf '{quoted}'\n  \
         to see it again:\n    \
         tools/xterm-compare/run.sh --size {} --stream '{quoted}'\n",
        found.size, found.size
    ));
    out.push_str(&found.xterm.drawn("  xterm"));
    out.push_str(&found.termlens.drawn("  termlens"));
    out
}

/// One line for a difference that the list knows: an entry that is wider
/// than it has to be hides a new one.
fn explained(name: &str, cause: &Explained) -> String {
    let says: Vec<String> = cause
        .differences
        .iter()
        .take(MOST_LINES)
        .map(|d| format!("{}: {}", d.part.name(), d.says))
        .collect();
    let stream = cause.stream.quoted();
    format!("known [{name}] '{stream}' {}", says.join("; "))
}

/// Counts what came out, and prints what is to be seen at once.
struct Report<'a> {
    known: &'a [Known],
    show_known: bool,
    began: Instant,
    spoke: Instant,
    /// On GitHub a line in this form is shown with the pull request.
    on_github: bool,
    same: u64,
    left_out: u64,
    /// How often each entry of the list was the cause.
    causes: Vec<u64>,
    /// Entries of the list that are not true, or were not compared.
    not_true: u32,
    /// How often each new difference came up, by its shortest stream.
    new: HashMap<(Stream, Size), u64>,
    unsteady: u32,
    failed: u32,
}

impl<'a> Report<'a> {
    fn new(known: &'a [Known], show_known: bool, began: Instant) -> Self {
        Self {
            known,
            show_known,
            began,
            spoke: began,
            on_github: std::env::var_os("GITHUB_ACTIONS").is_some(),
            same: 0,
            left_out: 0,
            causes: vec![0; known.len()],
            not_true: 0,
            new: HashMap::new(),
            unsteady: 0,
            failed: 0,
        }
    }

    fn error(&self, says: &str) {
        println!("{}{says}", if self.on_github { "::error::" } else { "" });
    }

    fn take(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::StillThere => {}
            Outcome::NotTrue(at, now) => {
                self.not_true += 1;
                let entry = &self.known[at];
                let (name, stream) = (&entry.name, entry.stream.quoted());
                self.error(&if now == Entry::LeftOut {
                    format!(
                        "[{name}] in known-differences.txt is not compared any more: termlens \
                         names something in '{stream}' that it does not carry out, see \
                         `Screen::unsupported()`. Take the entry out only if that is meant."
                    )
                } else {
                    format!(
                        "[{name}] in known-differences.txt is no longer true: on {} cells both \
                         show the same for '{stream}'. Take the entry out.",
                        entry.size
                    )
                });
            }
            Outcome::Failed { from, says } => {
                self.failed += 1;
                self.error(&format!("no comparison for {from}: {says}"));
            }
            Outcome::Examined {
                from,
                verdict,
                took,
            } => {
                if took > Duration::from_secs(10) {
                    println!("{} s for {from}", took.as_secs());
                }
                self.examined(&from, verdict);
            }
        }
        if self.spoke.elapsed() > Duration::from_secs(30) {
            self.spoke = Instant::now();
            println!("{}", self.so_far());
        }
    }

    fn examined(&mut self, from: &str, verdict: Verdict) {
        match verdict {
            Verdict::Same => self.same += 1,
            Verdict::LeftOut => self.left_out += 1,
            Verdict::Known(causes) => {
                for cause in causes {
                    self.causes[cause.entry] += 1;
                    if self.show_known {
                        println!("{}", explained(&self.known[cause.entry].name, &cause));
                    }
                }
            }
            Verdict::New(found) => {
                let seen = self
                    .new
                    .entry((found.stream.clone(), found.size))
                    .or_default();
                *seen += 1;
                if *seen == 1 {
                    print!("\nA NEW DIFFERENCE, from {from}\n{}", told(&found));
                    self.error(&format!(
                        "termlens and xterm differ for '{}' on {} cells: {}",
                        found.stream.quoted(),
                        found.size,
                        found.differences[0].says
                    ));
                }
            }
            Verdict::Unsteady(found) => {
                self.unsteady += 1;
                println!(
                    "\nUNSTEADY, from {from}. This differed, and in a new xterm it does not:\n{}",
                    told(&found)
                );
            }
        }
    }

    fn so_far(&self) -> String {
        let known: u64 = self.causes.iter().sum();
        let new: u64 = self.new.values().sum();
        format!(
            "{} s: the same {} times, a known difference {known} times, a new one {new} times ({} \
             of them). Left out, since termlens names something in it that it does not carry out: \
             {}.",
            self.began.elapsed().as_secs(),
            self.same,
            self.new.len(),
            self.left_out
        )
    }

    /// Whether all is as the list says.
    fn end(self) -> io::Result<bool> {
        println!("\n{}", self.so_far());
        // The stream of each entry was compared as well, and is not counted.
        let came_up = self.known.iter().zip(&self.causes).filter(|(_, n)| **n > 0);
        for (entry, count) in came_up {
            println!("  {count:6}  [{}]", entry.name);
        }
        let mut new: Vec<_> = self.new.iter().collect();
        new.sort_by_key(|((stream, _), count)| (std::cmp::Reverse(**count), stream.quoted()));
        for ((stream, size), count) in &new {
            println!("  {count:6}  new: '{}' on {size}", stream.quoted());
        }
        if self.failed > 0 {
            return Err(io::Error::other(format!(
                "{} streams could not be compared; see above. This says nothing about termlens.",
                self.failed
            )));
        }
        let good = new.is_empty() && self.not_true == 0 && self.unsteady == 0;
        if !good {
            println!("\nHow to read this, and what to do: tools/xterm-compare/README.md");
        }
        Ok(good)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(words: &[&str]) -> Result<Options, String> {
        Options::read(words.iter().map(|w| (*w).to_owned()))
    }

    #[test]
    fn options_read() {
        let got = options(&["--seed", "9", "--stream", r"\033c", "--size", "8x3"]).unwrap();
        assert_eq!(got.seed, 9);
        assert_eq!(got.stream.as_deref(), Some(r"\033c"));
        assert_eq!(got.size, Some(Size { cols: 8, rows: 3 }));
        for (wrong, says) in [
            (&["--sed", "9"][..], "no option `--sed`"),
            (&["--seed"], "--seed needs a value"),
            (&["--seed", "x"], "--seed: `x` is no number"),
            (&["--workers", "0"], "--workers takes 1 to 64"),
            (&["--termlens-only"], "goes with"),
        ] {
            let error = options(wrong).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }
}
