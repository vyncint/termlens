# Why termlens uses the emulator of `vt100`

**In short:** Three Rust emulators were compared in September 2026, and `vt100` stayed
(#150). `wezterm-term` is not on crates.io, and `alacritty_terminal` does not know
blinking text and brings 27 crates.

This page has the numbers behind the second decision in
[STABILITY.md](STABILITY.md#2-the-emulator). Since 0.12 the source of `vt100` is a part of
termlens, and [DESIGN.md](DESIGN.md#4-the-emulator) says why. The table is about the crates
themselves, as they were in the autumn of 2026.

## The candidates

| | `vt100` 0.18.1 | `alacritty_terminal` 0.26.0 | `wezterm-term` |
|---|---|---|---|
| On crates.io | yes | yes | **no**, only in wezterm's repository. `tattoy-wezterm-term` is somebody else's copy |
| Licence | MIT | Apache-2.0 only | MIT |
| Oldest Rust | 1.85 | 1.85.0, and it moves with the Alacritty program | that of wezterm, and it moves with it |
| Lines of source | 5,111 | 11,739 | more, in several crates (`wezterm-cell`, `-escape-parser`, `-surface`, `termwiz`) |
| Crates it brings (`default-features = false`) | 5: `vte`, `unicode-width`, `itoa`, `arrayvec`, `memchr` | 27, among them `polling`, `rustix`, `signal-hook`, `parking_lot`, `regex-automata`. Its half for a real terminal cannot be switched off | many, among them `image`, `serde`, `terminfo`, `url`, `unicode-normalization` |
| To use it without a window | `Parser::process(bytes)`, and the trait `Callbacks` for what it does not handle | `Term::new` and `vte::ansi::Processor::advance`, with a `VoidListener` | `Terminal::new`, made for a program that draws |
| Blinking text (`SGR 5`, `6`) | no | **no** | yes |
| Hidden text (`SGR 8`) | no | yes | yes |
| Text struck out (`SGR 9`) | no | yes | yes |
| Other attributes | none | underlines: double, curly, dotted, dashed, in a colour | the same and more |
| Mouse modes | one value, the last that was set | a flag for each, without 1005 | a flag for each |
| Keyboard of kitty, focus, paste, alternate screen, insert, origin, line feed mode | some of them | all | all |
| Characters of several code points | marks join the cell before. U+FE0F makes an emoji two columns wide | the same, in a list for each cell | split as Unicode says, the best of the three |
| History at another width | stays as it is | is wrapped again | is wrapped again |
| A sequence it does not know | calls `Callbacks::unhandled_*`, which feeds `Screen::unsupported` | ignored in silence | ignored in silence |
| New versions | rare: 0.16.2 in July 2025, 0.17.0 and 0.18.0 in October 2026 | several a year, with breaking changes | with wezterm |

## What termlens does by itself

Much of what a terminal does stands in front of the emulator, and would stay with any
other: the character sets, the tab stops, the questions and their answers, the title, the
clipboard, links and pictures. `Screen::unsupported` is fed from there and
from the emulator's callbacks.

## Why another one does not pay today

1. **A published crate cannot depend on `wezterm-term`.** crates.io refuses a dependency
   from git. It would have to be copied, and it is many times the 3,000 lines that the copy
   of `vt100` has.
2. **`alacritty_terminal` does not close the gap.** It knows two of the three missing
   attributes. It brings an event loop and a PTY, which termlens has, and five times the
   crates. Its oldest Rust would become that of termlens. And it ignores in silence what
   it does not know, so `Screen::unsupported` would have nothing to say.
3. **What was missing is there now, or is accepted.** The three attributes are in the copy.
   The mouse modes come from termlens's own reading of the output (#151, #693). How
   characters of several code points look is pinned by a test, and no candidate promises
   to follow Unicode *and* has the rest of this table.

## What would reopen the question

- **A published emulator** that knows all three attributes, runs without an event loop,
  and says what it does not handle. Then it is worth a trial behind a feature, with the
  tests in `fixtures/` as the judge. The comparison with Ratatui's own buffer and the
  fixture `unicode-torture` are the two that would change.
- **Somebody who needs a history that is wrapped again** at another width.
  `Terminal::resize` says why it is not. An emulator that can do it would be a reason, and
  not yet a decision.
