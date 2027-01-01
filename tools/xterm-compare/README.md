# The comparison with xterm

termlens says what a program has drawn in a terminal. This tool holds that
against a real one. It writes the same output to
[xterm](https://invisible-island.net/xterm/) and to termlens, asks both what is
on the screen, and compares the answers.

The job `xterm` in [`ci.yml`](../../.github/workflows/ci.yml) runs it for every
pull request.

## Run it

```sh
sudo apt-get install xterm xvfb xauth    # once, on Debian and Ubuntu
tools/xterm-compare/run.sh
```

No window opens, since xterm gets an X server of its own that draws to no
screen. The run takes about a minute on four processors.

| To | Options of `run.sh` |
| --- | --- |
| look at one output in both terminals | `--size 20x6 --stream 'ab\033[2;3Hc'` |
| see a random stream from a log again | `--seed 2 --number 1234` |
| search for ten minutes, from a seed nobody had | `--seed 900 --minutes 10` |
| check the known differences alone, in seconds | `--known-only` |

Without an xterm, termlens's half still works:

```sh
cargo run -p xterm-compare -- --termlens-only --stream 'ab\033[2;3Hc'
```

| Exit code | What it says |
| --- | --- |
| 0 | Nothing differs but what the list has. |
| 1 | Something else differs, or an entry of the list is no longer true. |
| 2 | Nothing could be compared. That says nothing about termlens. |

## Read a failure

This one came up when "erase to the cursor" left the cell under the cursor as
it was:

```text
A NEW DIFFERENCE, from the table of sequences
  text: row 1 reads "" in xterm, "7" in termlens (from column 1)
  the shortest stream that shows it, on 11x5 cells:
    printf '7\033[H\033[1J'
  to see it again:
    tools/xterm-compare/run.sh --size 11x5 --stream '7\033[H\033[1J'
  xterm: 11x5, cursor at row 1, column 1
    |           |
    and 4 blank below
  termlens: 11x5, cursor at row 1, column 1
    |7          |
    and 4 blank below
```

The stream is as short as it gets: without any one piece of it, both screens
are the same. Here it writes a `7`, goes back to the corner, and erases.

One of the two is wrong, and it is not always termlens. These say who:

- the manuals of the terminals that xterm imitates, at
  [vt100.net](https://vt100.net/docs/vt510-rm/);
- xterm's [list of its sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html),
  and its source. There `charproc.c` carries out a sequence, and `screen.c`,
  `util.c` and `cursor.c` do the work;
- [LIMITATIONS](../../docs/LIMITATIONS.md), which has what termlens does
  differently and knows about.

If termlens is wrong, repair it, and write a test for it in `crates/termlens`.
If xterm is wrong, or if the difference is meant, add it to the list.

There are four other messages:

- **An entry "is no longer true".** Your change made both terminals show the
  same where they did not before. Take the entry out of the list, and put its
  stream into `REPAIRED` in [`table.rs`](src/table.rs), so that every run goes
  on comparing it. If LIMITATIONS has a sentence about it, take that out.
- **An entry "is not compared any more".** termlens now lists something in its
  stream in `Screen::unsupported`. Nothing with that in it is compared. If your
  change was not about that, it is the fault to repair.
- **"no comparison".** xterm did not start or did not answer. That says nothing
  about termlens. Run the job again.
- **`UNSTEADY`.** The two differed, and with a new xterm they did not. So what
  xterm shows depends on what it was given before, or on the time. That is a
  fault of this tool and not of termlens.

## Add a known difference

[`known-differences.txt`](known-differences.txt) has all of them, and begins
with the format. An entry names the pieces that bring the difference about,
because one difference comes up in many streams:

```text
[two-mouse-modes]
size: 20x6
stream: \033[?1000h\033[?1002h
parts: mode
needs: \033[?9h|\033[?100*h \033[?9h|\033[?100*h
shows: mode * is off in xterm, on in termlens
why: termlens reports each mouse mode that was set and not reset, and xterm
  only the last one (docs/DESIGN.md says why).
```

Be strict. An entry with too few `needs` hides faults that have nothing to do
with it. `shows` narrows it further: it is what the comparison must say. If the
difference is always in the last column, say so with `<last>`, and a fault in
another column is still found. Then run `--known-only`, and the stream from the
failure.

## What is compared

- Each cell: its character, its two colours, and whether it is bold, dim,
  italic, underlined, blinking, reversed, hidden or struck through.
- Each row: its whole text, marks included, and whether it goes on in the next.
- The rows that have scrolled off the top of the main screen.
- The cursor: its place, its shape, and the answer to `CSI 6 n`.
- The modes that both terminals answer for, such as the alternate screen,
  origin mode, insert mode, bracketed paste and the mouse modes.
- The title of the window.

## What is not compared

A green run says nothing about these:

- a change of the window's size;
- pictures, links, the clipboard, bells and changes of the palette;
- synchronized updates and the keyboard protocol of kitty, which xterm does not
  have;
- a stream with a sequence that termlens says it does not carry out
  (`Screen::unsupported`): the whole stream is left out. A test in
  [`generate.rs`](src/generate.rs) has the words that this concerns;
- whether a wrap is pending. Only the next character shows that;
- the kind and the colour of an underline, and a line above the text;
- the history while the alternate screen is up;
- more than five marks on one character, and the marks that only give a
  direction or join;
- whether the last row goes on, since no row comes after it;
- output that arrives in several reads. termlens's own tests cut their output
  at every byte;
- what the first request for UTF-8 (`ESC % G`) in the life of an xterm does: it
  forgets the character sets. Every xterm here has had one before a stream.

## How it works

A small program runs inside each terminal. It writes the output, then the
questions, and sends the answers back. xterm answers for each cell
(`DECRQCRA`, `XTREPORTSGR`) and prints its rows and its history. termlens is
read through its library. Each stream gets a new termlens, and an xterm that is
reset.

There are four kinds of streams:

1. The one of each entry of the list, which must still differ.
2. The tables in [`table.rs`](src/table.rs): each sequence from each kind of
   place, each attribute and colour, and each state through each reset.
3. The output in the string literals of this repository's Rust files, and its
   saved screens.
4. Random ones, of fixed seeds. Their sequences are in
   [`generate.rs`](src/generate.rs), and the numbers in front of them say how
   often each comes up. Small screens make the edges come up often.

A stream that differs is made shorter for as long as it still differs. What the
list knows is then taken out of it, and the rest is compared again. So a known
difference does not hide a new one.

xterm runs with the settings that [`xterm.rs`](src/xterm.rs) lists, each with
its reason. It is also made to finish each scroll before the next piece of
output comes. By default it puts scrolls off, and what it shows would then
depend on how fast the output arrives.
