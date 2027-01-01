# termlens-cli

The `termlens` command runs a terminal program, written in any language, and
shows you the screen it drew. It saves that screen to a file, says what changed
between two saved screens, and turns one into a picture.

```sh
cargo install termlens-cli --locked
```

On this page:
[Four examples](#four-examples) · [All options](#all-options) ·
[How to read the output](#how-to-read-the-output) · [In CI](#in-ci) ·
[Details](#details)

## Four examples

`todo.sh` is a small full-screen program. It shows a list with one selected
entry and waits for a key.

**1. Look at a program.** The screen goes into the file, and what happened to
the program goes to standard error:

```console
$ termlens inspect --size 40x6 ./todo.sh > before.txt
--- still running (killed on exit) ---
$ cat before.txt
size: 40x6  cursor: 5,7
todo   2 open

  Alpha
> Beta

q quits

styles:
0: 0-3 bold
3: 0-7 reverse
```

**2. See what changed.** The same program, with another second entry:

```console
$ termlens inspect --size 40x6 ./todo.sh Betta > after.txt
--- still running (killed on exit) ---
$ termlens diff before.txt after.txt
size: 40x6   cursor: 5,7
  3 │> Beta                                  │> Betta
    │     ^^                                 │     ^^
… 5 rows unchanged
```

This is how it looks in a CI log. In a terminal, the changed letters are red
and green instead, without the `^^` below them.

**3. A program that fails.** `inspect` shows what was on its screen, and still
exits with `0`: the last line has the program's own exit code.

```console
$ termlens inspect --size 40x3 sh -c 'echo "no config file"; exit 3'
size: 40x3  cursor: 1,0
no config file


--- exited: exit code 3 ---
```

**4. A screen behind a key.** `--wait`, `--press` and `--type` are done in the
order in which you write them. Then `inspect` prints the screen:

```console
$ termlens inspect --size 40x3 --wait "Your name?" --type Ada --press Enter \
    sh -c 'printf "Your name? "; read -r name; echo "Hello, $name!"'
size: 40x3  cursor: 2,0
Your name? Ada
Hello, Ada!

--- exited: exit code 0 ---
```

A saved screen also becomes a picture:

```sh
termlens render --svg --out app.svg before.txt
```

## All options

| `inspect` | What it does |
|---|---|
| `--size COLSxROWS` | size of the window (80x24) |
| `--wait TEXT` | first wait until this text is on the screen |
| `--press KEY` | press a key: `j`, `Enter`, `Esc`, `Space`, `Up`, `F5`, `Ctrl-c`, `Alt-x` |
| `--type TEXT` | type this text, without Enter |
| `--ansi` | paint the screen in colour when it goes to a terminal, so that a selected entry shows |
| `--idle MILLIS` | the screen counts as drawn once the output has been quiet this long (300) |
| `--timeout SECONDS` | the longest that each wait takes (5) |
| `--cwd DIR` | run the program in this folder |
| `--env KEY=VALUE` | set a variable for the program; can be repeated |
| `--inherit-env` | hand on all your variables, not only `PATH` |
| `--` | end of the options; the program comes next |

| `diff` | What it does |
|---|---|
| `--color WHEN` | `auto` (the default), `always` or `never` |
| `--` | end of the options |

| `render` | What it does |
|---|---|
| `--svg` | an SVG picture |
| `--html` | an HTML fragment |
| `--ansi` | in colour, for a terminal |
| `--text` | the text format, with its list of colours and styles |
| `--json` | the JSON document of the crate's `serde` feature |
| `--out PATH` | write there instead of to standard output |
| `--` | end of the options |

| Everywhere | What it does |
|---|---|
| `-h`, `--help` | print the help, also after a command |
| `--version` | print the version |

A value can follow its option or be attached with `=`, as in `--size=100x30`.
`--wait`, `--press` and `--type` can be repeated.

## How to read the output

```text
size: 40x6  cursor: 5,7     40 columns, 6 rows; the cursor is in row 5, column 7
todo   2 open               row 0: rows and columns are counted from 0

  Alpha
> Beta                      row 3

q quits

styles:                     everything that is not plain text
0: 0-3 bold                 row 0, columns 0 to 3: bold
3: 0-7 reverse              row 3, columns 0 to 7: swapped colours, usually the selected entry
```

[The format of a saved screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md)
has all the rules. In a terminal, `inspect` prints the plain text without the
`styles:` list. Use `--ansi` to see the colours there.

`--- still running (killed on exit) ---` is the normal case for a program with
a screen: it waits for a key, and `inspect` ends it once it has the picture.
`--- still running at the deadline (killed on exit) ---` means that the output
never went quiet, or that nothing appeared, until `--timeout`.

| Exit code | Meaning |
|---|---|
| `0` | done, also when the program ended with an error |
| `1` | `diff` found a difference; or a text that `inspect` waited for never came, or a key could not be sent |
| `2` | termlens could not do it: bad arguments, an unreadable file, or a program that could not be started |

## In CI

Save the screen once, commit the file, and compare on every run. `diff` exits
with `1` on a difference, so the step fails and shows what changed:

```yaml
- run: cargo install termlens-cli --locked
- run: cargo build
- run: |
    termlens inspect --size 80x24 ./target/debug/myapp > now.txt
    termlens diff expected.txt now.txt
```

For tests written with the library, the
[report action](https://github.com/vyncint/termlens/blob/v0.12.0/.github/actions/report/README.md)
in this repository uses this command to put the screens of failed tests on the
run's summary page.

## Details

**What `inspect` waits for.** The wait ends on whichever comes first: the
program exits, or, once it has drawn something, its output has been quiet for
`--idle` milliseconds. `--timeout` bounds both, and a program still running
when the wait ends is killed.

**Keys and waits.** Put a `--wait` with a text of the next screen before a key
that belongs to it. Without one, the first key waits until the program has drawn
its screen, as above, and the others follow at once. After the last key,
`inspect` waits as above, and its quiet time begins with that key, so the
program has `--idle` milliseconds to begin its answer. Each of these waits has
its own `--timeout`.

- `--wait` looks for the text as `Screen::contains` does, within one row and
  without the blanks at the row's end, so `"> "` at an empty prompt is never
  found and `">"` is. If the text does not come, nothing is written to standard
  output. The message and the screen go to standard error.
- `--press` takes one character, or one of `Enter`, `Esc`, `Tab`, `Space`,
  `Backspace`, `Insert`, `Delete`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`,
  `PageUp`, `PageDown` and `F1` to `F12`, in capital or small letters. `Ctrl-`
  goes before a letter, `Alt-` before any character, and both of them and
  `Shift-` before an arrow and the keys from `Insert` on: `Ctrl-Right`,
  `Shift-F5`. `Shift-Tab` and `Alt-Enter` work too. `Ctrl-1`, `Ctrl-Enter` and
  `Shift-Enter` are refused, because a terminal has no code for them.
- `--type` sends the text as it is. Enter is a key of its own.

There are no conditions, loops or other checks. Whatever needs more is a test,
in [any language](https://github.com/vyncint/termlens/blob/v0.12.0/docs/ANY-LANGUAGE.md)
or with the library.

**What the program sees.** A window of 80x24 (or `--size`). Your variables are
cleared except for `PATH`, and it gets `TERM=xterm-256color` and
`SHELL=/bin/sh`. `--inherit-env` keeps your environment instead, but for
`TERM`, `COLUMNS` and `LINES`, and `--env` sets single values, those three
included. Options end at the first argument that does not begin with `-`, so
`--` matters only for a program whose name does.

A program finds your home folder without `HOME` too, because the system knows
it. So a shell that you look at adds to your history, and an editor to its
settings. `--env HOME=DIR` gives it another folder.

`inspect --cwd DIR` runs the program in `DIR`, which must already exist. A
relative `DIR` is taken from where termlens runs, and a relative program
path such as `./demo` is found inside `DIR`, where the program runs.

**Saved screens.** A saved screen is the snapshot text format termlens prints
(an insta `.snap`, with or without its header; the block a wait error prints;
a `TERMLENS_ARTIFACT_DIR` file), or the JSON the crate's `serde` feature
writes. `diff` colours the changed cells on a terminal, unless `NO_COLOR` is
set, and stays plain in a pipe.

`diff` and `render` read `-` as standard input, for a screen that arrives on
a pipe — out of a CI log, or from the tool that made it a moment earlier.
Only one of `diff`'s two operands can be `-`, since stdin is read once:

```sh
termlens inspect ./myapp | termlens render --svg --out shot.svg -
termlens diff expected.snap -   < actual.snap
```

`--` ends the options, so a file whose name begins with `-` can be named
(`termlens render --text -- -x.snap`); a `-` after it is still standard input.

**Large files.** `diff` and `render` refuse an input in the text format that is
larger than 1 GiB, with exit code `2`. The format holds one screen, and the
largest possible one takes about 110 MB, so no real file comes near. The limit is
there so that `render --text /dev/zero` stops instead of filling the memory.

JSON has no such limit, because it also holds the history and the images.
50,000 rows of history with their styles, 120 columns wide, are 1.25 GiB. So
JSON is read as it arrives. The memory it takes depends on the screen and the
history, not on the length of the file.

**Writing with `--out`.** `render --out PATH` writes there instead of to
stdout, and creates nothing when the render fails. `--out -` is standard
output, and a file named `-` is `./-`. A file already at PATH is written into,
not replaced, so it keeps its other names, its owner, its group and its
permissions, an ACL among them. The part that needs new room goes first: a
write that fails, on a full disk or at a file size limit, leaves the file as
it was. A shell redirect cannot promise that — `> file.svg` truncates the file
before termlens runs, so a failed render leaves an empty image attached to the
bug report.

On Unix a Ctrl-C or a `SIGTERM` in the middle of the write waits until it
is over. Two things can still leave PATH holding some of each rendering: a
run that is killed outright, and a full disk under a file system that puts
every change in a new place, as btrfs and ZFS do.
