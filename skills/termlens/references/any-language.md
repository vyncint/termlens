# Test a program in any language

<!-- A copy of docs/ANY-LANGUAGE.md, made by tools/skill.sh: change it there. -->

termlens starts a finished program and looks at its screen. So your program can
be written in Python, Go, C or anything else, and it does not matter which
library draws the screen.

This page uses a small Python program. You need `python3` and
[Rust](https://rustup.rs), which brings the `cargo` command. On Windows the
Python command is often called `python`.

`ask.py`, the program:

```python
name = input("What is your name? ")
print(f"\033[1;32mHello, {name}!\033[0m")
```

## 1. Look at it

No test and no Rust code:

```sh
cargo install termlens-cli --locked
termlens inspect --size 40x4 python3 ask.py
```

The program and its arguments are separate words. Do not put quotes around
them.

To see what comes after a key, say what to do first:

```sh
termlens inspect --size 40x4 --wait "your name?" --type Ada --press Enter python3 ask.py
```

## 2. Notice when the first screen changes

Still no Rust code. Save how the screen should look, once:

```sh
termlens inspect --size 40x4 python3 ask.py > start.snap
```

Later, compare the screen with the saved one. The exit code is 1 when it looks
different:

```sh
termlens inspect --size 40x4 python3 ask.py | termlens diff start.snap -
```

## 3. Press keys and check the answer

`termlens inspect` with `--press` shows one screen. To check several, one after
the other, write a test in a small Rust project beside your program:

```sh
cargo new --lib screen-tests
cd screen-tests
cargo add --dev termlens
```

`screen-tests/tests/ask.rs`, the test:

```rust
use termlens::{Key, Terminal};

#[test]
fn greets_by_name() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(40, 4)
        .current_dir("..") // ask.py is one folder above this Rust project
        .args(["ask.py"]) // first the arguments,
        .spawn("python3")?; // then the program

    t.wait_until(|s| s.contains("What is your name?"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Hello, Ada!"))?;

    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");
    Ok(())
}
```

Run `cargo test` in `screen-tests`. It passes the first time, because this test
needs no saved screen.

The test passes your environment variables on to the program. If you call
`env_clear()`, `PATH` is gone too, and you have to give the full path of the
program.

The program finds your home folder either way. A shell, an editor or a Python
prompt keeps a history there, and a test that types into it adds to yours. Give
such a program a folder of its own: `.env("HOME", dir)`.

## 4. Run it in CI

Use the compare command of step 2:

```yaml
- run: cargo install termlens-cli --locked
- run: termlens inspect --size 40x4 python3 ask.py | termlens diff start.snap -
```

Or run the test of step 3:

```yaml
- run: cargo test
  working-directory: screen-tests
```
