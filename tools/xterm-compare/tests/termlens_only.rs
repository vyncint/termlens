//! The half of the tool that needs no xterm, run as somebody types it. It
//! proves that the program inside the terminal, the questions and the
//! reading of the answers work, on every system the tool builds on.

#![cfg(unix)]

use std::process::{Command, Output};

fn run(words: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xterm-compare"))
        .args(words)
        .output()
        .unwrap()
}

fn printed(words: &[&str]) -> String {
    let output = run(words);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_stream_is_shown_as_termlens_draws_it() {
    let got = printed(&[
        "--termlens-only",
        "--size",
        "8x3",
        "--stream",
        r"ab\033[1;31mc東\033[2;8Hxy",
    ]);
    assert_eq!(
        got,
        "8x3: 'ab\\033[1;31mc東\\033[2;8Hxy'\n\
         termlens: 8x3, cursor at row 3, column 2\n    \
         |abc東   |\n    \
         |       x| wraps\n    \
         |y       |\n    \
         row 1, columns 3-5: bold fg=1\n    \
         row 2, columns 8-8: bold fg=1\n    \
         row 3, columns 1-1: bold fg=1\n"
    );
}

#[test]
fn a_sequence_termlens_does_not_carry_out_is_named() {
    let got = printed(&["--termlens-only", "--stream", r"\033[5i"]);
    assert!(got.contains("termlens does not carry out ^[[5i\n"), "{got}");
}

#[test]
fn a_random_stream_comes_again_from_its_two_numbers() {
    let words = ["--termlens-only", "--seed", "3", "--number", "8"];
    assert_eq!(printed(&words), printed(&words));
}

#[test]
fn a_word_it_does_not_know_ends_it_with_2_and_the_usage() {
    let output = run(&["--nonsense"]);
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("no option `--nonsense`"), "{said}");
    assert!(said.contains("usage: xterm-compare"), "{said}");
}
