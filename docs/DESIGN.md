# termlens — Design

Notes for who works on termlens: how it works inside, and why. This document is
the contract for the semantics of the waits and for the boundary of the
emulator, so change those only with a matching change here. The contract for
saved screens is [SNAPSHOT-FORMAT.md](SNAPSHOT-FORMAT.md).

On this page:
[1. Four layers](#1-four-layers) · [2. Wait semantics](#2-wait-semantics) ·
[3. What a `Screen` holds](#3-what-a-screen-holds-and-how-it-is-saved) ·
[4. The emulator](#4-the-emulator) ·
[5. Environment policy](#5-environment-policy) ·
[6. Input encoding](#6-input-encoding)

## 1. Four layers

**In short:** termlens starts your program in a pseudo-terminal (PTY), an
imitation of a terminal that the system offers. A thread reads everything the
program prints and passes it to a small terminal emulator. A `Screen` is a copy
of what that emulator shows at one moment.

```mermaid
flowchart TB
  test["test code"]
  l4["4 · assertions<br/>wait_until / wait_frame / wait_idle / wait_exit · Screen queries · insta snapshots"]
  l3["3 · Screen<br/>immutable Arc-backed grid snapshots · Cell · Style · cursor · title & modes — termlens's own types"]
  l2["2 · emulator<br/>internal trait: bytes in · snapshots out · open sequence or update · modes · resize<br/>the source of vt100"]
  l1["1 · PTY<br/>portable-pty · reader thread · resize TIOCSWINSZ → SIGWINCH · lifecycle lock"]
  app["child app<br/>spawned in the PTY, unmodified"]

  app -->|"escape-sequence bytes"| l1
  l1 -->|"reader thread · mutate under lock, notify waiters"| l2
  l2 -->|"snapshot on demand"| l3
  l3 -->|"predicates · dumps embedded in every timeout"| l4
  l4 --> test
  test -.->|"send · click · drag · paste · resize · signal"| l1
  l1 -.->|"stdin bytes · SIGWINCH"| app
  classDef ours fill:#2563eb,color:#ffffff,stroke:#1d4ed8,stroke-width:1px;
  class l1,l2,l3,l4 ours
```

Output goes up, along the solid arrows: the program writes, the reader thread
reads, the emulator draws, and a wait looks at a `Screen`. Input goes down, along
the dashed ones, in the form that fits the modes the program has switched on
([section 6](#6-input-encoding)).

**The reader thread reads all the time,** and not only during a wait. So a program
that prints a lot never fills the kernel's buffer and stops, and nothing is lost
between two waits. The thread has a duplicate of the PTY's master and a share of
the `Monitor<EmuState>`: the state, its mutex, and who waits for it. It passes
each piece of output to the emulator under the lock and then wakes the waits. At
the end of the output it sets `eof` and ends. Nobody joins it, because nothing it
may be stuck in may hold up a `Drop`.

**It ends with the terminal, whoever still has the PTY open.** Nothing outside can
end a `read(2)` that sleeps. So on Unix the thread waits in `poll(2)`, on macOS in
`select(2)`, and looks every 50 ms whether the terminal was dropped. If so it
takes in what is there, no more than a PTY holds, and ends, and the writer thread
after it (`output.rs`). Why: #917, a helper that left the program's group and kept
its terminal kept both threads too.

For the same reason it never reads only to find the end. A hang-up with nothing
left to read, seen twice in a row, tells the end. A program can close its terminal
and open it again, and a read in between would sleep until it writes.

### A program asks its terminal something

**In short:** Many programs ask their terminal something when they start, and wait
for the answer. termlens answers what it knows, as a terminal does. Where it would
have to guess it stays silent, and the next timeout says so.

```mermaid
sequenceDiagram
  participant P as program
  participant R as reader thread
  participant E as emulator
  participant W as writer thread
  P->>R: text, the question CSI 6 n, more text
  R->>E: everything up to the end of the question
  E-->>R: the cursor is in row 3, column 7
  R-)W: the answer, into a queue
  R->>E: more text
  W->>P: CSI 3 ; 7 R
```

The emulator stops at each question, as it does at the end of a frame. So the
answer is about the moment of the question, and not about what came after it in
the same read. Answers are made under the lock of the state and written after it
is given back. Nobody ever holds that lock and the writer's together.

| The program asks | with | and gets |
|---|---|---|
| what kind of terminal it is | DA1 (`CSI c`, `ESC Z`), DA2 | `?62;22c`, a VT220 with colours. It claims nothing that the emulator cannot do |
| where the cursor is | DSR, `CSI 6 n` | the place. In origin mode the rows count from the top margin, as in xterm (#689) |
| how large the text area is | `CSI 18 t` | columns and rows |
| which colours it has | `OSC 10 ; ?`, `OSC 11 ; ?`, or both in one | the two of the builder |
| whether a mode is on | DECRQM, `CSI ? n $ p`, `CSI n $ p` | on, off, or "not known", see below |
| what a key sends, and other capabilities | XTGETTCAP | what termlens does, see below |
| the size of a cell, and whether pictures are shown | `CSI 14 t`, `CSI 16 t`, DA1, `a=q` | only what the test has declared, see below |

kitty asks with `CSI ? u` whether its keyboard protocol is there. That stays
unanswered on purpose: the protocol says that a program learns "no" from the
answer to DA1, as on any other terminal.

**Modes.** An answer is true or "not recognized". That matters, because a program
that asks before it uses synchronized output then switches it on, and `wait_frame`
works with a program that nobody changed for termlens.

- A mode whose state is known exactly is reported as set or reset.
- The ANSI form is answered as xterm does it: insert mode and new line mode by
  their state, and what xterm knows and never sets as permanently reset. Keyboard
  lock and local echo are not modelled. They are reported as termlens behaves, and
  that is xterm's default (#830).
- With no mouse mode on, each of them is reported as reset. "Not recognized" there
  would close a circle: the program would take it that there is no mouse, never
  ask for one, and `click` would then blame the program.

**The mouse modes are kept twice,** because there are two questions. A terminal
reports clicks in one way, that of the last mode that was switched on, and `click`
has to encode for it (`Screen::mouse_mode`). But a program can ask for several:
crossterm sends three. Which ones it asked for is in `Screen::mouse_modes`, and
DECRQM answers from that. Switching off any of the four ends all reports and
empties the set, as in xterm. Both are kept by the sequence tracker. Why: #693,
#832, #962.

**Capabilities.** XTGETTCAP is answered from a table of what termlens does, and not
from a terminfo file. A key's entry holds the bytes that `send` writes for it in
the cursor-key mode in force. So a program that reads the table and compares its
input with it finds a match (#831). Any other name gets the answer "unsupported".
That is the half that matters: a program would believe a guess, and a refusal lets
it decide. One request may ask for many names, and each gets an answer, up to
4096 bytes of names (#932).

**Two answers are declared by the test, and not derived.** The size of a cell in
pixels (`cell_size`) and whether pictures are shown (`graphics`) are facts about a
terminal, and the emulator has neither. Both are "no" until the test says
otherwise. Why there is a way to say it: a program that asks before it draws is
told no, and rightly takes its other path. Its code for pictures never runs then,
and no test can reach it.

**What stays unanswered is named.** The next timeout says "the application queried
the terminal (…) and received no answer". It keeps eight different questions and
counts the rest. It names the last one, and calls it a cause only if no output
came in a later read. `answer_queries(false)` switches the answers off and not the
message.

A question that no table knows cannot be recognized as one. But a program that
waits for an answer writes nothing after it. So when the output ends in a sequence
that nobody carried out, a timeout names that one: "if it waits for an answer to
that, none will come". It says "if", because a mode can come last too. Why: #993.

**The clipboard is captured, and not answered.** `OSC 52` with data is no question.
It is the payload under test, and the program's own message "copied" proves only
that the code ran. So the last write is in the `Screen`, decoded, with the
selections as the program named them. Data that cannot be read is `None` and never
an empty text, so that a test for an empty clipboard does not pass on it. Reading
the clipboard (`OSC 52` with `?`) is a question, and stays unanswered.

### A test writes to the program

**In short:** Keys and answers go through one queue to a thread of their own, because
a write can block for as long as the program does not read. A send waits for that
thread up to its deadline, and then says what it saw.

**The queue has no limit in its number, and one in bytes:** 1 MiB for answers. The
reader thread puts them in, and it may never block: a reader that waits stops the
drain, the program then waits for the drain, and both wait for ever. A limit of a
number of entries was tried twice, one for each answer and one for each read, and
both lost answers of programs that did nothing wrong. Everything in the queue is
written in one go.

**A send is acknowledged when its last byte is written,** whatever stands behind it
in the queue (#944). The test's thread waits for that in steps of `POLL_CAP`, and
looks at the terminal in between, because on Linux a write to a closed terminal
can sleep on. So a send to a program that ends says that it has ended (#770).

**Input is written in pieces, and a piece never ends inside a key.** A write that
blocks does not say how much of it went in. So one large piece would make a
program that reads slowly look like one that does not read (#907). And a program
that gets an `ESC` as the last byte of a read takes it for the Escape key (#916).
So a piece ends where a key, a report, an answer or a character ends. The first
ones have 2 KiB and 1.5 KiB, so that a send arrives in the reads it would have
without this, and the others 256 bytes.

**Was the program reading?** That decides what a failed send says. It counts as
reading from the last moment when input went in that a full queue could not have
taken. What an empty queue takes in says nothing (#919).

| System | How that is known |
|---|---|
| Linux | The thread asks the PTY for room, at most 50 ms apart, and writes only when there is some. A queue is full when a read would find 4,095 bytes, or when there was no room for 50 ms. Once full, it has room again after 300 bytes have been read, and then after every 512. |
| other Unixes | A write blocks. One that was held up for 50 ms, or went past what a queue can hold (4 KB on macOS), went into a full one. |
| Windows | Nobody can know: the console takes input whether it is read or not. The message says only how much went in. |

After that moment the program counts as reading for half a second, for a quarter
of the deadline, or for twice as long as the read took to make room, whichever is
longest. A send that fails in this time says that the program reads more slowly
than the deadline allows, and how many bytes went in.

**How much the program left unread** is asked when a wait fails (#790). The master
cannot see that queue, and the slave can. So the slave is opened by name, asked
with `FIONREAD`, and closed again at once: kept open it would hide the end of the
output. The number is what a read would return now. In raw mode that is every
byte, and in line mode only whole lines. On Linux it ends at 4,095, so the message
says "at least" there. Linux and macOS are measured, and on other systems the note
is left out.

**Answers can be lost in one case, and nobody can see it.** In raw mode a full
queue blocks the writer, so the answers stay here, are counted, and the next error
says how many. In line mode Linux throws away what comes after 4 KB, and the write
still succeeds.

**The writer has a duplicate of the master,** so that the PTY layer's own writer
can stay with the terminal and be closed under the lifecycle lock
([section 2](#the-instant-exit-caveat-macos-pty-teardown)). On Windows there is
nothing to duplicate, and the thread has the writer itself (#771).

**An error or a panic?** `send`, `paste`, `click` and the others return a `Result`.
Whether the program is there to take the input is a fact about the run, and a test
may want to handle it. `Key::F(13)` panics: no terminal has such a key, so the
mistake is in the test itself.

### On Unix termlens starts the program itself

**In short:** portable-pty opens the PTY, and termlens starts the program in it. There
are two reasons: a program that cannot be executed has to be an error of `spawn`, and a
start must not copy the test process.

**An error that got lost.** portable-pty closes every descriptor in the child, and with
them the one through which Rust's standard library reports a failed start. `spawn` then
said `Ok`, and the program was dead (#563). The usual causes are a script whose
interpreter does not exist, with `\r` at the end of its first line for example, and
arguments that are too long for the system.

`src/spawn.rs` builds the command that portable-pty would build, and starts it in one of
two ways:

| | With `posix_spawn` | With `fork` and `execve` |
|---|---|---|
| Where | Linux with glibc 2.34 or newer | macOS, musl, an older glibc |
| What runs in the child before the program | nothing of the test process | a few calls that take no memory and no lock |
| How long it takes, in a test process with 1 GB | 1.4 ms | 29 ms |

**Why `fork` is the second choice** (#1003). The child is a copy of the test process with
a single thread in it. If another thread held a lock at that moment, it is held there for
ever, also the one of the memory allocator. And the copy takes longer the more memory the
test process has, while every other start and end waits for it.

Both give the program the same start:

- **The file.** `./x` and `../x` are looked up in the working directory, and a bare name
  along the program's `PATH`. `sub/x` is looked up in the working directory first
  (#592). `argv[0]` is the name as it was given.
- **The folder** is that of the test process, unless the builder names another. If it is
  not there, that is an error, and the program is not started in another one. The folder of
  the test process can be deleted while it is in it. The program then gets it all the
  same (#935).
- **The environment** is the inherited one, without `COLUMNS` and `LINES`, unless
  `env_clear` was called. Then come the values that termlens sets
  ([section 5](#5-environment-policy)), and those of the test.
- **A session of its own,** with the PTY as its controlling terminal, and with the usual
  reaction to signals.
- **No other open file** of the test process.
- **A script without a `#!` line** is run by `/bin/sh`, as in every shell. An empty file or
  a program for another processor is not (#1002). After a `fork` it is the same child that
  tries the file and then the shell. macOS closes the terminal when the first child that had
  it ends, so a second child would find it dead.

A unit test starts one program in each way, and through portable-pty, and compares what it
finds. So a portable-pty that changes its own start fails that test.

**The error names what is wrong,** because the system's own answer often points at the
wrong file. "No such file" for a script that is there means its interpreter, and for a
program its loader. "Permission denied" can be the file, its interpreter, or a folder in
the place of the file (#839).

**`posix_spawn` is checked before it is used.** Two of the calls it needs are newer than
the oldest glibc that Rust supports, so they are looked up while the program runs. Under
qemu and valgrind it reports a start that has failed as a success. So a file that cannot be
executed is tried once, and `fork` is used unless that gives the right error. On macOS
`posix_spawn` cannot give the program a controlling terminal: without one there would be no
Ctrl-C and no hang-up.

Three cases are still portable-pty's: a bare name that is not in `PATH`, a PTY that cannot
be opened by its name, and a start with `fork` in a test process that ignores `SIGCHLD`.

**One gap is left.** `openpty` opens the PTY, and a moment later it is marked so that no
other program inherits it. A program that another thread of the test starts by itself in
this moment gets it too, and then the output does not end before that one does. That was
measured in a few of a thousand starts at once.

### Windows: a console stands between

**In short:** On Windows the program does not write into the PTY. It writes to a console,
a program of Windows, and that console writes to termlens. Which console it is decides what
a test can see.

| | Windows' own (`conhost.exe`) | Microsoft's newer one (`OpenConsole.exe`) |
|---|---|---|
| What it sends | a drawing of its own of the program's screen | the program's output as it is |
| How one gets it | it is there | its folder is on PATH. The [`conpty` action](../.github/actions/conpty/README.md) does that |
| Of 21 sequences, sent on as they came | 5 on Windows Server 2025 and Windows 11, 7 on Server 2022 | all 21 |
| Lost | questions, pictures, some modes, tab stops | nothing |
| Changed | the end of a frame comes before what was drawn in it. Colours are written in another order, and links get other ids | nothing |

`tests/conpty_probe.rs` measured that, and the `windows` workflow does it again on demand.

**What the console says for itself is kept apart from what the program says**
(`console.rs`, #978). Both consoles ask the terminal something before they start the
program, and do not start it without an answer. So what comes first is the console's:

| | Windows' own | the newer one |
|---|---|---|
| asks first | where the cursor is, `CSI 6 n` | the same, and what the terminal is, `CSI c` |
| says next | a title: the path of the program | that it wants focus reports and its own key format |
| after a resize | its screen once more | where its cursor is |
| when the program asks Windows for the mouse | on Server 2025 and Windows 11 `?1003;1006h`, on Server 2022 nothing | `?1003;1006h` |

- **`CSI c` at the start tells the newer one.** Windows' own never asks that. termlens does
  not look for the files, because a later Windows may come with the newer console.
- **These questions are always answered,** also with `answer_queries(false)`.
- **The title is dropped** if it is the path of a program. So `Screen::title` is empty until
  the program sets one.
- **The newer console asks for focus reports again** whenever the program ends them. The
  first request after that is the console's, and is passed over.

**The mouse of a program with crossterm is the console's word.** crossterm writes no mode
on Windows. It asks Windows with a call, and the console turns that into the mode in the
table. With Windows' own on Server 2022 nobody hears of it, so `click` refuses: termlens
cannot tell such a program from one without the mouse. A program that writes the modes, and
reads its input as escape sequences, has the mouse with every console.

**An erase from Windows' own console does not mean what it means to xterm.** On Server
2022 that console erases where the program wrote spaces:

| It sends | It means | xterm, for a program that writes the same |
|---|---|---|
| a row up to the edge, and then `CSI K` | nothing is left to erase, and the next character begins the next row | the cursor is still on the last column. So that cell is erased, and the next character goes there |
| `CSI 43 X` while reverse is on | 43 cells in reverse, which is the rest of a highlighted row | 43 blanks. An erase has the colours in force, and no other attribute |

So termlens takes the erases of a console that draws as that console means them, and those of
a program as xterm does.

**termlens finds the program itself, and gives it the variables of the test process**
(`spawn.rs`). portable-pty would do both, but in a way of its own:

| | portable-pty | termlens, as on Unix |
|---|---|---|
| The variables | those that Windows keeps for the user, and with them another `PATH` | those of the test process |
| `target/debug/myapp` | no such file | `target/debug/myapp.exe` |
| `npm` | the shell script `npm` | `npm.cmd`, which stands beside it |
| `npm` with an argument that has a blank | `C:\Program`, which is not there | `C:\Program Files\nodejs\npm.cmd`, run by `cmd.exe` |
| The argument `a=1&b=2` of a batch file | `a=1` | `a=1&b=2` |
| `python3.11`, if there is none | `python3.exe` | an error |
| A file that is no program | asks Windows to start it | an error |

**Windows is not asked about a file that is no program.** It takes one that is called `.exe`
for a program of 16 bits, and makes a note of that for its statistics. When two threads of a
process are there at once, that can end the process without a word (0xc0000409, in
`Upload16BitUTCData` of `kernel32.dll`). With eight threads that started such a file, it
happened in 17 of 24 runs on Windows Server 2025, and in 3 of 24 on Server 2022. So termlens
reads the beginning of the file first.

**A batch file gets its arguments as they were given.** `cmd.exe` runs it, and reads the line
first. So termlens writes the line as `std::process::Command` does: an argument stands in
quotes, unless each of its characters is harmless, and a quote inside is two. A test hands on
275 arguments, with every pair of the characters that `cmd.exe` reads.

But portable-pty makes the line of a program from its words, and puts a `\` before a quote,
where the quotes then end for `cmd.exe`. So that gets `/c %=line%`, and the line is in this
variable. It puts the variable in first, and does not look for a `%` in it again. The name
begins with `=`, so `set` does not list it.

**`spawn` does not wait for a click** (`no_box.rs`). Of a program for another processor
Windows can show a box that says so, and its call returns once somebody has clicked. In the
steps of a workflow on GitHub such boxes are switched off, and at a desk they often are not.
So termlens switches them off for the thread that looks for the program and starts it, and
returns the error. The program itself has the setting of the test process.

**A program hears Ctrl+C, whatever the test process does** (`ctrl_c.rs`, #1083). Windows lets
a process ignore Ctrl+C, and every process that it starts takes that over. Git's bash makes
all that it starts without a terminal ignore it, as in a workflow step with `shell: bash`. So
termlens switches it on for as long as a program takes to start, and then back. No call tells
how it was before. termlens looks where Windows keeps that, which is not documented, and
believes what it finds only if its own call has changed it.

**Typed input goes through the console too.** With Windows' own, an input can wait for the
next one, when it arrives just as a program begins to read text. That console notes who is
waiting for input only after it has let go of its lock. An input that comes in between finds
nobody to wake. Microsoft repaired this in April 2025, and the newer console has the repair:
it held nothing back in 488,167 rounds.

On a quiet machine the moment is over within 750 µs. So 45 of 31,119 rounds of five inputs in a
row met it on Server 2025, and none of 167,975 lines that were typed at the sight of a prompt.
With every processor busy, 52 of 238,887 such lines waited, whether text and Enter came in one
write or in two. crossterm waits for the console's handle before it reads, and is not
affected. termlens cannot see any of this. So a test that sends several inputs in a row waits
for the effect of each, or is skipped there.

**The end of the program is not the end of the output,** on either console. The pipe stays
open until the console is closed. So there the end is the program's exit, and a time for what
may still come.

**Each console gets the time it needs.** Windows' own draws when it gets to it, some sixty
times a second. So its pauses are longer, and its last drawing comes after the program's end.
The newer one is as fast as a PTY. The times are in `console::Kind`, each with what was
measured.

A test that one console or Windows itself makes impossible is skipped there, and says why
([CONTRIBUTING.md](../CONTRIBUTING.md#3-testing-policy) §3). CI runs the whole suite with each
console.

## 2. Wait semantics

**In short:** A wait looks at the screen each time the program has printed
something, until the condition is true or the time is up. It can answer in the
middle of a repaint, because nothing in the output says where a repaint ends. The
three rules deal with that.

```mermaid
stateDiagram-v2
  state "look at the screen" as look
  state "sleep until there is output, 50 ms at most" as sleep
  [*] --> look
  look --> sleep: not yet
  sleep --> look
  look --> [*]: true, the screen is returned
  look --> Timeout: not yet, and the time is up
  look --> Eof: not yet, and the program has closed its terminal
```

### What all waits have in common

**Every wait ends.** The builder's `timeout` says when, 5 s by default, and each
wait has a twin ending in `_for` that takes a time of its own. There is no wait
without an end, on purpose. A program that hangs has to give a failure that one can
read, and not a job that is stopped after six hours. Every error has the whole
screen in it.

**It ends early if it can.** A program that has closed its terminal prints nothing
more. So a condition that is false then fails at once, with `Error::Eof`.

**The error says what the condition could not see.** If rows have left the window
at the top, it says how many, and how many of them the history still has. A text
that was printed and scrolled away at once otherwise looks like one that was never
printed. The wait does not know what the condition was looking for, so the note
says only what is true (#955).

**Who wants the state gets it before the reader thread.** One mutex guards the
emulator. The reader takes it to apply output, and every wait, `screen()`, `resize`
and send takes it too. But a mutex is not fair: a thread that lets go of it has it
again before one that sleeps wakes up. So the monitor (`wait.rs`) counts the
threads that want it, and the reader stands back for them. Why: #910, a wait of one
second that took fourteen.

It stands back for 5 ms, and for up to 80 ms if they did not get their turn, because
the PTY has to be drained on a busy machine too. That costs 3 to 7 % of the time of a
flood of output.

**A condition runs under that lock,** so nothing that it can reach may take it. A
`Recorder` is within its reach, because a test may stop a recording in the
condition. So a recording has a lock of its own. The reader takes it while it holds
the state's, and nobody does it the other way round. The terminal holds the
recording weakly, so it goes with the `Recorder` (#914).

**Looks that take long are spaced out.** A look holds the lock that the reader
needs. Once one takes 5 ms or more, as on a very large window, the next waits for
as long as the last one took. So at most half of the time goes into looking, and a
wait takes less than twice as long as the program needs to write. An ordinary
screen is not spaced at all. The screen that the wait ends on is always looked at.
`tests/large_grid.rs` holds that to a multiple of the time the writing takes, and
not to a time (#854).

### What each wait looks at

| Wait | It looks at | It answers when |
|---|---|---|
| `wait_until` | the grid as it is | the condition is true |
| `wait_frame` | whole frames only | the condition is true of one |
| `wait_idle` | the output | none has come for a time |
| `wait_stable` | the picture on display | it has not changed for a time |
| `snapshot_after` | both | the condition is true, and then the picture has not changed for 100 ms |
| `resize_and_wait` | the grid, once the program has drawn for the new size | the condition is true |
| `wait_exit` | the program | it has ended, and all it wrote is on the screen |

`wait_until` returns the screen that the condition accepted. It answers for
everything that was drawn up to there.

### `wait_frame`

A program can mark where a repaint begins and where it ends, with the private mode
2026 (synchronized updates). The reader thread stops at each end and takes the
screen there, even if the same read has more. So the condition never sees half a
frame, and the wait returns the frame that it matched.

**The last 8 frames are kept, and each can answer once.** A call begins with the
oldest frame after the one that was returned last. From that follow:

- Several frames in one read can be tested one by one, in the order in which they
  were drawn. Asking backwards fails.
- A frame that was finished before the call and never returned still counts. So a
  fast program cannot slip one past between two waits.
- `send(key)` and then `wait_frame(the old state)` fails, and does not pass on the
  old picture.

**After a resize only a new frame counts.** A resize to another size steps past
all the frames so far, and past the one that is open at this moment, because it was
begun at the old size. A program that draws for the new size inside a frame it had
begun before needs one more. A resize to the same size changes nothing (#836).

**What a frame is.** An end that closes a beginning. An end alone, as programs send
it to be sure, is none. A beginning inside an open frame does nothing, as in kitty.
A frame that changed nothing counts, because the number counts repaints and not
changes (#838).

**Not every frame is built.** Of more than 8 in one read the first would be dropped
before anybody can look, so only the last 8 become a `Screen` (#900). With a
recorder every one does.

A timeout says why there was no frame: the program marks none, and then it points
at `wait_until`, or it has begun one and not ended it (#837).

### `wait_idle`

It answers when nothing has come for the given time, and the output has not stopped
in the middle of something: a sequence, a character of several bytes, or an open
frame. `emu/seq.rs` knows that. It is no parser for a terminal, and has just enough
state for this question. Otherwise the timeout says in the middle of what the output
stopped, with the first 24 bytes of a sequence (#772). The end of the output counts
as quiet.

**Quiet is a sign that the program has finished drawing, and no proof.** Use
`wait_until` with something that the screen shows, or `wait_frame` where the program
marks its frames.

### `wait_stable`

It answers when the picture on display has not changed for the given time: no cell,
not the cursor, not the size. So a bell, a question of the program, or a repaint of
the same picture do not hold it up, where `wait_idle` waits on. It returns the
newest screen with this picture, so that its counters are right.

**On display is not always what the grid holds.** While a frame is open, a terminal
shows the picture from before it, and that is what the wait looks at and returns. A
program that repaints without a pause is inside a frame at almost any moment (#918).
So the emulator stops at the beginning of a frame too, and the reader keeps the
screen of that moment for as long as a wait watches. Bells inside the frame count
on it, because no terminal holds them back.

To settle inside an open frame the wait has to see that the program goes on ending
them: one must have been completed since the picture was first still for long
enough, and no other picture shown. A frame that is never ended looks just like the
next one until then. The wait goes on to its deadline, and the error names the open
frame.

### What counts as a change

**In short:** A wait looks at the screen now and then, so a picture could come and go
between two looks. The reader thread watches for that (#899). The difficult part is
another picture that it sees: the program may have shown it, or it may be half a
repaint.

Each look leaves the reader a copy of the picture, and it compares the two before it
applies more output. A row that nothing was written to is neither copied nor compared
again (#1006).

**A pause tells the two apart** (`stillness.rs`). The end of a read says nothing. One
read brings no more than the PTY holds, 4,095 bytes on Linux, so most of them end in
the middle of a repaint. A wait that took each for a change never settled on a
screen that was drawn again and again and never changed (#909).

| Before the reader compares | another picture is |
|---|---|
| nothing has come for 2 ms, or the program has asked something and may be waiting for the answer | a change: the program has left it on display |
| output came without a pause | perhaps the first part of a repaint. It counts only as time in which the first picture was not there |

With Windows' own console a pause takes 25 ms, because that console draws one repaint
in several goes ([Windows](#windows-a-console-stands-between)).

**The picture has held still** in one of two cases. No other one was there for the
whole time. Or the pauses with this one on display make up seven tenths of the time,
from the first of them to the end of the last. Two pictures that take turns never get
there, even if the reader misses every pause of the second: two turns of one and one
turn of the other are two thirds.

**How long a pause was must not depend on the reader.** So while a wait watches, the
reader takes in all there is, up to 16 KB, before it applies any of it, and it asks for
more after every 512 bytes (`intake.rs`). Then it is known when each piece came, however
long it lay here. Before that, a picture shown for 6 ms was missed in a debug build.

**A comparison is not free.** After a pause all of the picture is compared. In the
middle of output it is the size, the cursor, the cursor's row and the last rows in
which a change was found. The rest follows once three times as long has passed as the
last full comparison took.

[LIMITATIONS.md](LIMITATIONS.md#waiting) says what this does not see.

### When the quiet time begins

`wait_idle`, `wait_stable` and `snapshot_after` have two rules in common (#988).

**It counts from the last change or the last input, whichever came later.** For
`wait_idle` it is the last output instead of the last change. Quiet before the call
counts, so a screen that has been still for long is taken at once. Quiet before an
input does not: otherwise a wait after a key returned the picture from before the
key, and a saved screen of it passed for good. An input is a key, text, a paste, the
mouse, the focus, a signal, and a resize too.

**It does not begin before the program has drawn something.** The screen of a new
terminal is still as well, so a program that starts slowly was recorded as an empty
screen. Drawn is what can be seen: a character that is no space, a picture, a cell
with a colour, or the cursor away from the top left and not hidden. A title, a mode
or a cleared screen is nothing drawn. Once the program has ended, the wait does not
ask for it.

### `wait_exit`

It answers when the program has ended and everything it wrote is on the screen. Those
are two questions.

**Has it ended?** The wait asks the system after 1, 2, 4 and so on up to 20 ms. The
reader thread often knows sooner, because a program that ends closes its terminal. So
it wakes the wait, which then asks again after 20 µs, 40 µs and so on. It returns 0.1
to 0.3 ms after the end.

Two kinds of systems keep to the slow steps. On Windows the output does not end with the
program. And where a program is started with `fork`, terminals that end sooner make more
starts meet, and each of them slows down the others (#1008).

**Is everything on the screen?** What the program wrote is in the terminal by the time it
has ended. What is missing is the reader:

| The case | The wait goes on until |
|---|---|
| nobody else has the terminal open | the end of the output |
| a helper still has it open | the helper has had half a second for output of its own. After that, until the reader has once found nothing left |
| that helper writes on and on | as much was applied as can have been written by the end of the program |
| Windows, where the output never ends | the console has had its time, half a second or a tenth, and nothing comes any more |

If its time is up before that, the next call goes on waiting. Asking twice is allowed:
the answer is kept.

### `Drop`

**In short:** When a `Terminal` goes, also because a test fails, termlens ends the program
and what that has started in this terminal. It first asks, as a terminal window does when
somebody closes it. Who is still there 200 ms later is killed.

On Unix it does this in four steps:

1. It sends `SIGHUP`, and `SIGCONT` right after it. A program that was stopped handles a
   signal only once it goes on (#1000).
2. It waits until nothing of it is running, 200 ms at most (`HANGUP_GRACE`).
3. It sends `SIGKILL` to what is left.
4. It fetches the status of the program, so no zombie stays behind.

**Who gets the signals.** All of the program's process group, because a helper under
`nohup` would otherwise run on, in a terminal that nobody holds (#714). On Linux also the
other groups of its session: a shell with job control gives each job a group of its own
(#835). `/proc` lists them there. Other systems have no such list, and such a job can
outlive the drop. `Terminal::signal` reaches the program alone.

**Why it waits for all of them.** The program may be a shell that ends at once, while the
one that it has started still saves its state (#920). Or a handler starts a helper that
saves, and ends (#1009).

**A number is only signalled while it is the program's.** Linux gives the number of a
process away again when nothing uses it any more. A program that has ended keeps it until
somebody fetches its status. So nobody does that before the last signal, and a program is
known by the time of its start as well. In a sandbox with 700 numbers a drop killed a
stranger before that, 5 of 720 times (#1008).

**A program that the test may not signal,** one that `sudo` has started, is hung up by its
terminal. Nobody needs a permission to close that. So the drop closes it before it waits,
and not after (#1000).

**An error that says how the program ended** looks at its status and leaves it where it is
(#996). Fetched there, it would be missing here, and the drop would signal nothing any
more. What can be said is one of four things, in the same words everywhere: an exit code,
a signal, that something else has fetched the status, or that the program has closed its
terminal and still runs.

### `screen()` is the grid as it is

`wait_frame` is the only one that looks at whole frames. `screen()` returns the grid
as it is, and that can be in the middle of a repaint, also for a program that marks
its frames.

This is on purpose. If `screen()` gave the last whole frame, a condition could match
a text that the following `screen()` does not show, because the condition looks at
the grid. That would be worse than half a repaint. And in one case half a repaint is
what a test needs to see: when the program hangs in it. That is why the errors show
the grid too.

So this is how to get a whole picture:

| You waited with | Use |
|---|---|
| `wait_frame` | the `Screen` that it returns |
| `snapshot_after` | the `Screen` that it returns |
| `wait_until` | `wait_stable` after it, and the `Screen` that this returns |
| nothing of these | a condition that names what the program draws last |

### The three rules for a wait without a race

They are in the [README](../README.md#waiting-without-flakes) for users. Here is where they come
from. `wait_until` promises one thing: all output up to the byte that made the
condition true is on the screen. Nothing marks the end of a repaint, so that byte
can be in the middle of one, and in the middle of a row:

```rust
t.wait_until(|s| s.contains("NORMAL"))?;      // the last row
assert!(t.screen().contains("Tasks 1/10"));   // the same row, and still on its way
```

That failed in 2 of 15 runs on a busy machine. So:

1. **One condition for everything, and then look at the screen that the wait
   returns.** A `Screen` is one moment. Two waits are two, and so are a wait and a
   `screen()` after it.
2. **Name what the program draws last.** That is the right end of the last row in
   many programs, or the place where the cursor comes to rest. Only you know it.
3. **Let the screen come to rest before you compare all of it.** A saved screen has
   cells that no condition names. `snapshot_after` and `assert_screen_snapshot!`
   wait for the condition and then for 100 ms without a change.

`wait_frame` is no fourth rule. It rules out half a frame, and the condition still
has to say what you mean. After `send(key)`, `wait_frame(|s| s.contains("MENU"))` can
return a frame from before the key that shows a menu too. So name what the key
changes.

### The resize that nobody hears

A program hears of a new size through the signal `SIGWINCH`, and only once it has a
handler. Before that the signal is ignored, and nothing keeps it. crossterm installs
its handler at the first `event::poll` or `event::read`, a moment after most programs
have drawn their first screen. So a test that waits for this screen and resizes at
once can fall into the gap. It did in 40 of 5,133 runs of a ratatui program on a busy
machine, and in none of 5,959 where the test first pressed a key and waited for its
effect (#1014).

So press a key before the first resize. A program can close the gap itself with one
`event::poll(Duration::ZERO)?` before its first picture, as the fixtures do. A timeout
without any output since the resize names this as a possible reason.

### The trap after a resize

`resize` changes the grid at once. But what is on it is the old picture, cut off or
filled up, until the program has drawn again:

```text
before               right after resize(12, 4)      when the program has drawn
┌──────────────────┐ ┌──────────┐                   ┌──────────┐
│tasks 20x4        │ │tasks 20x4│ the old picture,  │tasks 12x4│
│> milk            │ │> milk    │ cut off at the    │> milk    │
└──────────────────┘ └──────────┘ new edge          └──────────┘
size() = (20, 4)     size() = (12, 4) already       size() = (12, 4)
```

So `wait_until(|s| s.cols() == 12 && s.contains("milk"))` is true at once, of the old
picture. There are three ways out:

- **`resize_and_wait(cols, rows, condition)`.** It asks the condition only after the
  program has drawn something since the resize: printed a character, shown a picture,
  or changed a cell. Output alone is not enough. Hiding the cursor, setting a mode or
  asking a question leaves the old picture as it is (#788).
- **`wait_frame`,** where the program marks its frames. Only one that was begun after
  the resize counts.
- **`resize`, and then a condition that only the new picture fulfils:** a text that
  needs the new width, or the last row at its new place.

`resize_and_wait` does not replace the rules above. It returns the first screen that
the condition accepts, and the rest of the repaint may still be on its way. And a
program that draws by itself can draw once more at the old size before it hears of
the new one.

**Output from before the resize is applied before it** (#989). The end of the output
can still be in the PTY when the resize comes. Applied after it, a frame from before
would pass for the answer. So a resize waits until nothing is left in the PTY and the
reader holds nothing, or until as much was applied as can have been written by then.
In most cases that is one look. It waits for a second at most, because a program
that draws without a pause never lets it finish, and then an old frame can follow.
`FIONREAD` on the master does not help: Linux leaves out what is still in its own
buffers.

**With Windows' own console the old picture comes back as output.** That console draws
its screen again after a resize, with the text from before it. So something is drawn
even if the program draws nothing, and a condition that the old picture fulfils is
true of it. There the condition has to name what only the new layout has. The console
also applies the resize a little later, on a thread of its own, so the program's next
lines can still be laid out for the old width (#499). Microsoft's newer console does
neither.

### The instant-exit caveat (macOS PTY teardown)

**In short:** On macOS, output can be lost if a program writes it and ends within its
first milliseconds. So let such a program read something before it ends.

When a program ends, macOS throws away what is still in its terminal, and sometimes
reports a signal instead of the exit code. That happened in about 1 of 80 starts on a
busy machine. termlens makes it as rare as it can, because its reader runs before the
program starts. It cannot rule it out.

What always works, and what termlens's own tests do: the program's last act is to read
a line. The test checks the output, sends Enter, and calls `wait_exit`. A real
application lives much longer and ends when it is asked to, so it is not affected.

**One lock for every start and every end.** macOS also gives the number of a closed
terminal away at once. So one thread that closed a terminal could take a new one away
from another thread, and its program died at birth, in about 1 of 800 starts. So
opening a terminal and starting its program is one step under a lock for the whole
process, and so is closing each descriptor of a master (`PTY_LIFECYCLE` in
`terminal.rs`). Reading and writing never touch it. Ending a program does not either:
the terminal is still open then, and while that took part in the lock every start
waited for every drop (#589).

### The history

**In short:** A `Screen` carries the rows that have scrolled off the top, as text.
They are copied while the output is applied, and never read later. So a `Screen`
stays what it was.

`scrollback_rows()`, `scrollback_text()` and `full_text()` have them, and every other
question is about the window alone. A test needs `full_text()` for a program that
prints its messages above a small live part, as an installer does.

**Two things shaped it.** A `Screen` is one moment, so the history is copied inside
`process` and nothing depends on the emulator afterwards. And a wait takes a `Screen`
at each look, so the history is made once for each piece of output that scrolled, and
shared. It is text, because a thousand rows of cells would decide the cost of every
wait. `scrollback_styles` keeps the cells too, and its documentation names the price.

**Where the rows come from.** The emulator keeps the rows that leave its main screen, and
they can be read whichever screen is up. After each piece of output termlens copies the
ones it does not have yet, each row once and whole. How many are new, the emulator's own
count says, and not the length of its history: that no longer grows when it is full, and
the rows cannot tell either, because equal lines are common.

Three things take rows out of that history again:

| What | What becomes of the copy |
|---|---|
| a hard reset, `ESC c` | It stays. The output is cut in front of the reset, so the rows from before it are copied first (#391) |
| `CSI 3 J`, from either screen | It stays too. A taller window finds no erased row to take back (#954) |
| a taller window | It takes the newest rows back onto the screen, and they leave the copy. That is settled at each resize, also behind the alternate screen (#678, #682) |

A line that `CSI M` deletes in the first row goes to the history as well, as in xterm
(#952).

On 50,000 lines through an 80x24 screen, the history takes about as much time as the
rest: 84 ms instead of 40 in a release build.

**A row keeps its width.** A resize wraps no row of the history again. To do that, the
history would need to know which rows belong together, and a thousand of them would be
laid out at each resize. Throwing the history away at a resize would take from a test
what it wants to look at. So `full_text()` can hold rows of two widths.

**A change of height moves rows between the window and the history,** as in xterm. A
shorter window pushes its top rows out, if the cursor is on the last row, and a
taller one brings the newest back. Those leave the history, so that no row is there
twice. A taller window moves down only by as many rows as the history has, and grows
at the bottom for the rest (#684). Two things differ from xterm on purpose, and
[LIMITATIONS.md](LIMITATIONS.md#the-window-and-its-history) has both: the screen
behind the alternate one goes by its own cursor (#966), and a reset or `CSI 3 J`
leaves the rows that were kept.

**The alternate screen has no history,** as in every terminal. That is why keeping one
by default costs a full-screen program nothing.

**How many rows have scrolled off in all** is counted too, for the note in an error.
A row that a taller window brings back is taken off again (#955).

**In a recording** each frame has the history of its moment. So a row lasts for as
long as a frame has it, and what only the frames still hold counts against
`record_budget` (#922).

## 3. What a `Screen` holds, and how it is saved

**In short:** A `Screen` is one observation: the cells, the cursor, and what the
program did besides drawing, such as a title, a copied text or a bell. Saved as
text it is the picture alone, and saved as JSON it is everything.
[The format of a saved screen](SNAPSHOT-FORMAT.md) has the rules for both, and
this section has the reasons.

### The picture, and the rest

The text format holds the picture and nothing else. So a fact that termlens
learns to see changes no file that exists, and `diff` compares what a person
would compare. `==` compares the whole observation. Two screens that look alike
before and after a bell are not equal, because they are different moments.

What is not in the picture is of three kinds:

| Kind | Examples | Why a test wants it |
| --- | --- | --- |
| what the terminal holds for the program | the title, the alternate screen, the modes, the shape of the cursor | a program that does not put it back leaves the user's terminal wrong |
| what the program has sent | the clipboard, links, images | it changes no cell, so a test of the screen passes with it and without it |
| counters | repaints, bells, visual bells | they only grow, so a test takes the difference around one step |

All of it is one struct, `TermState`, behind one `Arc`. A `Screen` is in every
`Error`, and a larger one makes `Result<T>` too large for clippy's
`result_large_err`. A clone then counts once and copies nothing.

**The cursor.** `DECSCUSR` sets the shape and the blinking with one number.
termlens reports them apart, because a test usually means one of them. "Never
asked" is a value of its own. The default of a terminal is mostly a block, but a
program that no longer asks for one is another program.

**Resets.** `RIS` (`ESC c`) sets the shape of the cursor back and ends an open
link, because a terminal that was just switched on has neither. It keeps the
title, as xterm does, and it keeps the records: clipboard, bells and links.
`DECSTR`, the soft reset, does what xterm's does, which
[LIMITATIONS.md](LIMITATIONS.md) lists. Why: #687.

**Links.** Two limits keep the list honest. It drops its oldest entries, so a
program that draws its links again with each picture still shows the current
ones. And a label that is too long is `None` and not its first part, which would
be a wrong answer. A link that was never closed is reported as open: in a real
terminal, all text after it belongs to it.

### Images

**Images are counted, not sequences.** kitty allows 4096 bytes in one sequence,
so an image of any size comes in several, and `a=d` deletes one. `GraphicsBuilder`
joins the pieces and says what each sequence does. Deletions are counted apart:
a program that removes what it drew and one that draws twice as much are
opposites. A deletion, a sixel or a `RIS` in the middle of an upload ends it. It
is no image then, and its bytes still count. Why: #587.

**Where an image lands** is noted at the end of its sequence, before anything
moves the cursor. That is why `process` feeds the parser in pieces. The tracker
is one byte ahead of the grid, and a place read too early would be the one from
before the whole read.

**The cursor moves behind an image** in a terminal that speaks the protocol. The
emulator follows the one that the test declared with `graphics()`, and moves
nothing without it:

- kitty puts the cursor on the last row of the image, one column past its right
  edge. `C=1`, `U=` and `P=` can say otherwise.
- xterm puts it on the last row of the sixel and leaves the column.

Both can scroll, with sequences that are fed to the grid, so what they scroll
away reaches the history like anything else. Why: #588, #697
for the margins, #929 for the scrolling of xterm.

**Decoding** is behind the feature `decode`, and it happens when a test asks. A
suite that only asks whether an image went out pays for nothing. The `Bitmap`
goes to the test and is never drawn on the grid. termlens has no image codec, so
`f=100`, a PNG, is refused by name.

**What is kept is limited**, to 4 MiB and 512 images by default
(`capture_graphics`). A recording keeps no more than that over all of its
frames, and drops its oldest ones for it (#855). An image past the limit has no
data. Decoding it is an error, because the first part of an image would decode
into a picture that looks right and is not.

### What a frame cost

That is a series and not a moment, so it is not in a `Screen`.
`Terminal::frame_timings` has one entry for each repaint, 512 at most: the time
between the two marks of the program (DEC 2026), and the characters between
them. Each mark is stamped at its own byte, so frames that arrive in one read
still have a time each. The time includes how fast the program writes into the
PTY. It is good for a trend, and not as a benchmark.

### Reading it back

**The text reader is lenient, and the JSON reader is strict.** People edit
snapshots, and the promise covers every file that a release has written, so a
form that was read once has to be read for good (#849). The JSON is written by
programs. `termlens render` and `termlens diff` print what they read, and a cell
with an escape sequence in it controlled the terminal of whoever ran them
(#582).

**The header ends the grid, and not the word `styles:`.** A program can have that
word on its screen (#296). The price is a file whose empty rows were removed by
hand: its list is read as a part of the screen. Of the two mistakes that is the
better one. A wrong row shows in a diff, and a lost one does not.

**Old layouts.** Nothing in the text says which version wrote it. So the reader
takes the layout of today, unless the row does not fit into the width of the
header:

- An emoji with the mark U+FE0F is two columns wide, or one if the row needs it
  (#723).
- A wide character without its second column is read where a row is too long
  otherwise. The leftmost ones count first, but one in the first column last,
  because no resize leaves one there (#643, #683, #782).

`tests/compat/0.11.6` has a file of each kind.

**Memory follows the header, and not the length of the file.** Both readers take
the rows as they come and refuse the first one too many (#713, #779). The history
has no limit in its number of rows, because `scrollback(n)` has none. So each row
has one, equal empty rows share their memory, and the reader asks the allocator
before it takes (#778).

**A key that the reader does not know** is refused in a cell and in a style, and
skipped elsewhere, because the cells are the picture (#991). Before 0.12 it was
skipped there too, and two screens that differed in nothing else were the same.
`GraphicsPayload` shows how to add one: its key for the background is written
only where it is not 0. A format without names, such as postcard, always has it
(#766).

**The command knows what it writes itself.** `insta` puts lines above a screen,
and `inspect` before 0.11 put one below it. `termlens` skips both, and
`Screen::parse` reads the format and nothing else (#340).

### Masks

`mask_rect`, `mask_matching`, `mask_cells` and `mask_matches` return a new
`Screen` in which nothing but the contents of cells differs. That is why they are
in the crate. A filter over the text would change how wide a field is, and move
every column behind it, while the list of styles still named the old ones. Both
columns of a wide character are replaced. One that has lost its second column is
one cell (#780).

The feature `insta` re-exports the crate `insta`, so that the macro and the
version in a test cannot differ.

## 4. The emulator

**In short:** A terminal emulator turns what the program writes into a grid of cells.
termlens uses the one of the Rust crate `vt100`, whose source is a private part of
termlens (`src/vt`). What xterm does and `vt100` does not, termlens does around it or in
its copy. None of its types is in the API, so it can be replaced without a break.

### The parts

```text
what the program writes
        │
        ▼
 seq.rs       follows the sequences: titles, modes, questions, links, pictures, frames
 colors.rs    puts colours into the spelling that the emulator reads
 vt100.rs     character sets, tab stops, the history
        │
        ▼
 src/vt       the grid, from the source of vt100
        │
        ▼
 a Screen     termlens's own types
```

The trait `Emulator` (`emu/mod.rs`) is as narrow as the reader thread allows: bytes in, a
`Screen` out, what has not ended yet, the modes, a resize. [BACKENDS.md](BACKENDS.md)
compares other emulators.

**What termlens adds in front of the grid:**

- **Line drawing and other character sets.** `ESC ( 0` and the shifts are followed here,
  and the glyph goes on in place of the letter. `DECSC` and `DECRC` keep the sets, one
  place for each screen, as in xterm (#685).
- **Tab stops.** The grid has one at every eighth column and no way to change that. So the
  stops are kept here, and a tab puts the cursor on the next one.
- **What nobody carries out** is noted for `Screen::unsupported`. A sequence is listed when
  it asks for something that termlens does not have. One that only switches off what was
  never on changes nothing, and is not listed: every program made with `ratatui` sends
  `CSI 59 m` in each frame. Nor is a control character for which xterm does nothing, such
  as NUL. The lists of these are in `emu/unhandled.rs`.

### Why the source is copied

It was a dependency until 0.11. Two things cost users something:

- **termlens did not fit into some projects** (#987). The crate wants `unicode-width`
  0.2.2, and `ratatui` 0.29 allows 0.2.0 only. Cargo takes one 0.2.x for a project, so
  `cargo add --dev termlens` failed there.
- **Every byte was read twice.** The crate has no blink, no conceal and no
  strikethrough, and a published crate cannot carry a patch for another. So termlens had a
  second parser for the three.

The price: about 3,000 lines are termlens's to look after, and a repair of the crate does
not arrive by itself. Three things keep that small:

- The first commit of the folder is the source of the crate, byte for byte.
  [`src/vt/README.md`](../crates/termlens/src/vt/README.md) lists what has changed since.
- The crate is still there for the tests. One of them gives both the same bytes and
  compares what they show (`src/vt/upstream.rs`). So a new version says by itself what it
  has changed.
- What termlens does not call was left out.

The licence is MIT. Its text is in the folder and in the published crate, and the licence
field names it.

### A look at the screen costs what has changed

**In short:** A new `Screen` takes over every row of the last one that nothing was written
to (#1006).

A wait looks after each piece of output, and most of them change a row or two. So each row
of the grid keeps what the last look made of it. A row that moves takes that along. And a
row of a `Screen` keeps the text that the first search made of it. So the condition of a
wait, too, reads only what has changed.

The worst mistake would be a row that counts as unchanged and is not: an old line in a new
screen. So no function that writes has to think of it. The cells are private to
`src/vt/cells.rs`, and the one way to change them drops what was made of them. In
termlens's own unit tests each look also reads the whole grid again, and compares.

### Output is taken in runs

Any byte may need something special, so the emulator looks at each one with care. But most
of them need nothing: plain text, and the digits inside a sequence. As many of those as
follow each other are one step (#1007). A letter goes the long way where it may mean
something else: in another character set, or in a link.

A short way that forgets something shows only now and then, where a read happens to end.
So one test takes random output both ways and compares everything after each piece, and
others end a read at every place.

### Where the grid is put right

| What | In `vt100` | In termlens, as in xterm |
|---|---|---|
| Blink, conceal, strikethrough | dropped. A test that a password is hidden would pass while it is on the screen | attributes of a cell, in the copy |
| The cursor after the last character of a row | one column past the end, where an erase finds nothing | on the last column, with a flag that the next character starts a new row (#814, #997) |
| The cursor, the scroll region and origin mode | each screen has its own | there is one of each. The cursor that `ESC 7` saves is the screen's (#819, #820) |
| The mark that a line goes on in the next row | set for fewer rows, and lost by a resize or an insertion | set wherever a character goes to the next row, and ended where xterm ends it (#994) |
| Insert mode, new line mode, switched-off line wrap, every kind of underline, a cursor saved by `CSI s`, `CSI ? 1047 h`, `CSI a`, `CSI e`, `ESC # 8` | not there | carried out |
| Bold and dim | each puts the other out | two attributes |
| A colour in another spelling, `38:2:…` for example | read in two of several | put into the form that is read (`colors.rs`). What is no colour goes with its `38` or `48`, and the rest counts (#956) |
| An erase | stores every attribute in the cells | the colour alone (#817) |
| Half of a wide character, left by an edit | keeps its colours | erased in the colour in force (#822, #891, #930) |
| A row that scrolls in | has no colour | has the colour in force (#818) |
| A taller window | a blank row for each one that the history has dropped | only rows that there are (#684) |

`src/vt/rules.rs` has a test for each of these rules, with its place in xterm's source.

### Held against a real xterm

**In short:** `tools/xterm-compare` writes the same output to xterm and to termlens, and
compares the two screens. CI does that for every pull request (#980).

Most rules in this section are xterm's, and were read in its source. A test of such a rule
repeats what its author understood there, right or wrong. xterm itself does not.

The output comes from four places:

- each sequence by itself, from each kind of place on the screen;
- what the tests of this repository write;
- random output, of fixed seeds in a pull request and of new ones once a week;
- the shortest output for each known difference.

[`known-differences.txt`](../tools/xterm-compare/known-differences.txt) says how far the
two are apart, each time with the reason: a limit of termlens, something that is meant, or
a fault of xterm. The job fails for a difference that is not on the list, and for an entry
that is no longer true. So the list cannot grow old.

The tool's [README](../tools/xterm-compare/README.md) says how to read a failure, and what
is not compared, such as a change of the window's size.

## 5. Environment policy

**In short:** A test should give the same result on every machine. So termlens sets
`TERM`, leaves out two variables that state a size, and can start the program with an
empty environment.

- **`TERM=xterm-256color`** is always set, because that is what the emulator speaks.
  `env("TERM", …)` sets another.
- **`COLUMNS` and `LINES` are not inherited.** curses and `tput` believe them before
  they ask the terminal. So a pair that the shell of the test run had exported laid the
  program out at that shell's size, also after a resize (#709). On the builder they
  can be set like any other.
- **`env_clear()` keeps what `env()` sets, in either order.** In
  `std::process::Command` the order counts, and a `TERM` that is lost by it is a trap.
- **`env_clear()` sets `SHELL=/bin/sh`,** unless the test sets another. Otherwise the
  PTY layer fills in the login shell of the machine (#221).
- **termlens makes up no `HOME`.** Without one a program asks the system for the home
  folder and finds that of whoever runs the test. An empty folder for each test would
  hide it. But its name would be another one in every run, and it would stand in every
  screen that shows a path. So the test decides, with `env("HOME", dir)`.

## 6. Input encoding

**In short:** A key has several forms, and which one is right depends on what the
program has asked its terminal for. The emulator knows that, and every send looks it
up. What the program did not ask for is an error, and never bytes that it would take
for keys.

**Keys.** `Key::encode` gives the form of xterm in its default mode. `send` gives the
arrow keys, Home and End as `ESC O …` while the program has the cursor keys in
application mode (DECCKM). Text that is pasted is marked only where the program has
switched that on (mode 2004).

**`Esc` and another key right after it are the same bytes as Alt with that key.** No
encoding can change that, and a program that reads both in one go cannot tell. Of an
`Esc` and a down arrow crossterm makes an `Esc` and the text `[B`. That happened to 4 to
18 of 100 pairs of keys.

So nothing goes out behind an `Esc` before the program has read it. Linux says when that
is, mostly after some 20 µs, and termlens waits for 150 ms at the most. Elsewhere nobody
says it, and termlens waits for 50 ms. It is the same for a key, a text, a paste, the mouse,
the focus and the answer to a query. `send(Key::Esc)` itself returns at once, so a test that
sends nothing after it loses no time.

That is for a program in raw mode. Before a program has switched to it, the terminal
collects whole lines, and Linux calls nothing unread. So a test waits for the first screen
before it types. And it is for the program that reads from this terminal. If that is tmux
or `script`, which hands the input on to another one, the two can still come together there.

Alt with a key is one input, so no test needs two of them for it. And some programs
themselves wait for more after an `Esc`: Neovim for 50 ms, vim for 100, those made with
Node.js for 500. They need a longer pause than termlens can know, and that is
`send_after(delay, key)`.

**A line prompt deletes characters, and not bytes** (#924). A program that reads whole
lines leaves the editing to the terminal driver, and that takes one byte for a
character, unless the PTY has the flag `IUTF8`. After Backspace half an `é` was left,
and the program read a line that is no UTF-8. So termlens sets the flag on Linux and
macOS before the program starts, as xterm, kitty and tmux do.

### The mouse

**The form follows the mode:** which events the program wants (`?9`, `?1000`, `?1002`,
`?1003`), and how they are written (`?1006`, `?1015`, `?1005`, the last one that was
set). Ctrl, Alt and Shift are added to the number of the button, for a click and for
the wheel alike. A release carries them as its press did, as in xterm (#701). X10
mode (`?9`) has neither modifiers nor a wheel.

The wheel has a type of its own for its modifiers, `ScrollChord`. A step of the wheel
has no release, so it must not be possible to hand one to `click_with`.

**A drag reports every cell on its way,** on a straight line. One report at the end
would do for a program that looks only where a drag began and ended. It would be wrong
for one that paints along the way, selects step by step, or reacts when the edge of a
pane is crossed.

**`mouse_down`, `mouse_move` and `mouse_up` do it step by step.** So a test can see the
middle of a drag, and the mouse over something without a button. The terminal remembers
which buttons are held, because the modes differ:

| Mode | A move is reported |
|---|---|
| `?1003` | always |
| `?1002` | while a button is held |
| `?1000`, `?9` | never, so `mouse_move` is an error |

A move has the number of the button that is held, or 3 without one, plus 32. With
several it is the lowest, left before middle before right, as xterm does it. To report
the one pressed last would turn a drag with the left button into one with the right
(#963).

**The focus** works the same way: `focus_in` and `focus_out` send only what the program
has asked for with mode 1004. Without them, no test could reach what a program does
when its window is not in front.
