# The comparison with xterm

termlens says what a program has drawn in a terminal. This tool holds that
against a real one. It writes the same output to
[xterm](https://invisible-island.net/xterm/) and to termlens, asks both what is
on the screen, and compares the answers.

The job `xterm` in [`ci.yml`](https://github.com/vyncint/termlens/blob/main/.github/workflows/ci.yml) runs it on every
pull request.

## Run it

```sh
sudo apt-get install xterm xvfb xauth    # once, on Debian and Ubuntu
tools/xterm-compare/run.sh
```

No window opens. xterm gets an X server of its own that draws to no screen.
It takes about three minutes on four processors.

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

It ends with 0 when nothing differs but what the list has, with 1 when
something else does or an entry of the list is no longer true, and with 2 when
it could not compare.

## Read a failure

EXAMPLE

The stream is as short as it gets: without any one piece of it, the two screens
are the same. The line with `run.sh` shows it again.

One of the two is wrong then, and it is not always termlens. These say who:

- the manuals of the terminals that xterm imitates, at
  [vt100.net](https://vt100.net/docs/vt510-rm/);
- xterm's [list of its sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html),
  and its source, where `charproc.c` carries out a sequence and `screen.c`,
  `util.c` and `cursor.c` do the work;
- [`docs/LIMITATIONS.md`](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md), which has what termlens
  does differently and knows about.

If termlens is wrong, repair it, and write a test for it in `crates/termlens`.
If xterm is wrong, or if the difference is meant, add it to the list.

There are three other messages:

- **An entry "is no longer true".** Your change made both terminals show the
  same where they did not before. Take the entry out of the list, and its
  sentence out of `docs/LIMITATIONS.md`.
- **"no comparison".** xterm did not start or did not answer. That says nothing
  about termlens. Run the job again.
- **`UNSTEADY`.** The two differed, and with a new xterm they did not. So what
  xterm shows depends on what it was given before, or on the time. That is a
  fault of this tool and not of termlens.

## Add a known difference

[`known-differences.txt`](https://github.com/vyncint/termlens/blob/main/tools/xterm-compare/known-differences.txt) has all of them, each with its
reason, and begins with the format. An entry names the pieces that bring the
difference about, because one difference comes up in many streams:

```text
[a-set-in-g2]
```

Be strict. An entry with too few `needs` hides faults that have nothing to do
with it. `shows` narrows it further: it is what the comparison must say. Then
run `--known-only`, and the stream from the failure.

## What is compared

- each cell: its character, its two colours, and whether it is bold, dim,
  italic, underlined, blinking, reversed, hidden or struck through;
- each row: its whole text, marks included, and whether it goes on in the next;
- the rows that have scrolled off the top of the main screen;
- the cursor: its place, its shape, and the answer to `CSI 6 n`;
- the modes that both terminals answer for, such as the alternate screen,
  origin mode, insert mode, bracketed paste and the mouse modes;
- the title of the window.

## What is not compared

A green run says nothing about these:

- a change of the window's size;
- pictures, links, the clipboard, bells and changes of the palette;
- synchronized updates and the keyboard protocol of kitty, which xterm does not
  have;
- a stream with a sequence that termlens says it does not carry out
  (`Screen::unsupported`): the whole stream is left out;
- whether a wrap is pending. Only the next character shows that;
- the kind and the colour of an underline, and a line above the text;
- the history while the alternate screen is up;
- more than five marks on one character, and the marks that only give a
  direction or join;
- whether the last row goes on, since no row comes after it;
- output that arrives in several reads. termlens's own tests cut their output
  at every byte.

## How it works

A small program runs inside each terminal. It writes the output, then the
questions, and sends the answers back. xterm answers for each cell
(`DECRQCRA`, `XTREPORTSGR`) and prints its rows and its history. termlens is
read through its library. For each stream there is a new termlens, and an xterm
that is reset.

There are three kinds of streams:

1. the one of each entry of the list, which must still differ;
2. the output in the string literals of this repository's Rust files, and its
   saved screens;
3. random ones, of fixed seeds. Their sequences are in
   [`generate.rs`](https://github.com/vyncint/termlens/blob/main/tools/xterm-compare/src/generate.rs), and the numbers in front say how often each
   comes up. Small screens make the edges come up often.

A stream that differs is made shorter as long as it still differs. What the list
knows is then taken out of it, and the rest is compared again. So a known
difference does not hide a new one.

xterm runs with the settings that [`xterm.rs`](https://github.com/vyncint/termlens/blob/main/tools/xterm-compare/src/xterm.rs) lists, each with
its reason. It is also made to finish each scroll before the next piece of
output comes. By default it puts scrolls off, and what it shows then depends on
how fast the output arrives.
