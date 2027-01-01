//! Writes the same output to a real xterm and to termlens, and compares the
//! two screens. `README.md` beside this says how it works and how to read
//! what it prints.

#[cfg(unix)]
mod ask;
#[cfg(unix)]
mod check;
#[cfg(unix)]
mod collect;
#[cfg(unix)]
mod generate;
#[cfg(unix)]
mod known;
#[cfg(unix)]
mod lens;
#[cfg(unix)]
mod picture;
#[cfg(unix)]
mod relay;
#[cfg(unix)]
mod run;
#[cfg(unix)]
mod shrink;
#[cfg(unix)]
mod stream;
#[cfg(unix)]
mod table;
#[cfg(unix)]
mod xterm;

/// The list of known differences, as it is in this checkout.
#[cfg(unix)]
const KNOWN_DIFFERENCES: &str = include_str!("../known-differences.txt");

/// This checkout.
#[cfg(unix)]
fn repository() -> &'static std::path::Path {
    std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    run::main()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("xterm-compare needs xterm and an X server, and runs on Unix alone");
    std::process::exit(2);
}
