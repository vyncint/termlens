# termlens — Design

Condensed architecture notes. This document is the contract for anything
touching wait semantics, the snapshot format, or the emulator boundary —
change those only with a matching change here.

## 1. Four layers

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

Data flows up (solid): child writes → PTY master → reader thread →
emulator → screen snapshots → assertions. Input flows down (dashed),
encoded to match the modes the application enabled (§6) → PTY master →
child.

**The reader thread** is the linchpin. It drains the PTY *continuously*, not
just inside `wait_*` calls, so a chatty program can never fill the kernel
PTY buffer and deadlock, and no output is lost "between" waits. It owns
nothing but a duplicate of the master and the shared `Monitor<EmuState>`
(the state's mutex, and who waits for it): every chunk is fed to the
emulator under the lock, then waiters are notified. On EOF (child exited and
released the terminal — reported as 0-read on macOS, EIO on Linux) it sets
the `eof` flag and exits. It is never joined: nothing it is in the middle of
may hang `Drop`.

It ends with the terminal too, whoever still has the PTY open. A `read(2)`
already asleep cannot be ended from outside, so on Unix the thread waits for
output in `poll(2)` (`select(2)` on macOS) and looks every 50 ms whether the
terminal was dropped; if so it takes in what is there, no more than a PTY
holds, and exits, and the writer thread after it (`output.rs`). It used to
sleep in the read, and a helper that had left the program's group with
`setsid` and kept its terminal then kept two threads, two descriptors and the
PTY for as long as it ran, and a core busy if it wrote on (#917). For the same
reason no read is made to find the end of the output where `poll` tells it, a
hang-up with nothing left to read, found twice in a row: a program can let go
of its terminal and open it again, and if it does so in between, that read
sleeps until it writes.

### The reader answers queries

Applications ask their terminal questions — DSR `CSI 6 n` (cursor
position), DA1/DA2 (device attributes), `CSI 18 t` (text-area size),
`OSC 10/11 ; ?` (colors, also as a list: `OSC 10 ; ? ; ?` asks for
both) — and block on the reply. A mute harness turns
every capability probe into a hang. termlens therefore answers, by
default, exactly what a real terminal answers and nothing more: the DA1
identity, which `ESC Z` (DECID) gets too, is VT220-with-color
(`?62;22c`), claiming no feature the
emulator cannot render, and kitty's `CSI ? u` probe is deliberately left
unanswered because its protocol resolves via the DA1 reply, exactly as
on a real non-kitty terminal.

`DECRQM` ("is private mode *n* set?") is answered too, and answering it
is what lets an application that *probes* before using synchronized
output turn it on against termlens — so `wait_frame` can work against a
program nobody modified for us. Every reply is truthful or absent:
modes whose state the emulator holds exactly report set/reset, autowrap,
which the backend cannot turn off, reports "permanently set" (#959), and
anything else reports "not recognized" rather than a guess. The ANSI
form (`CSI Ps $ p`) is answered as xterm's `do_ansi_rqm` answers it,
where termlens does what xterm does: insert mode, which termlens carries
out, reports set/reset (#830); the modes xterm knows and never sets
report "permanently reset", and CRM reset; KAM, SRM and LNM, which
termlens does not model, report the state it carries out whatever the
application sets, xterm's default, since that is no guess; and every
other ANSI mode "not recognized".

The mouse tracking modes used to show where that line falls. The
backend collapses `9`/`1000`/`1002`/`1003` into one mutually exclusive
value — rightly, for the *input* path: a terminal reports in exactly one
protocol, the last mode enabled wins, and disabling any of them turns
reporting off, which is what xterm does and what `click` must encode
for. But that value cannot say which members of the group an
application *asked for*; crossterm's `EnableMouseCapture` sends three at
once and only the last survives, so a probe for `1002` while `1003` was
also on could only be answered "not recognized" — honest, and provoked
on every run. The sequence tracker now keeps the requested set, beside
the focus flag and the window title that live there for the same reason
(the backend does not model them), so `DECRQM` answers each tracking
mode on its own evidence and `Screen::mouse_modes` reports the set,
while `Screen::mouse_mode` and the input path report the one protocol.
Both are facts; each is reported where it belongs. The one protocol is
the tracker's as well (#693): the backend turns its value off only on a
reset of the mode it holds, so after `?1002h ?1000l` it went on
reporting, where xterm — for which a reset of any of the four ends
reporting — sends nothing. The same reset empties the requested set
(#832): xterm then holds no tracking mode, and `DECRQM` there answers
each one reset, so a set that kept the modes the reset did not name
had `DECRQM` report a mode on that nothing reported in. A reset of
`1001`, highlight tracking, ends reporting too, as in xterm (#962);
setting it is not implemented, and is on the unsupported list.
With no tracking mode active — the state every application probes from
at startup — every tracking mode reports reset, which is what lets
capability detection succeed: answering "not recognized" there would
close a loop on itself, where the application concludes the terminal has
no mouse, never enables tracking, and `click` then refuses, blaming the
application for a decision we caused.

Two answers are **declared rather than derived**, and they are the exception
that shows where the honesty rule actually points. A cell size in pixels
(`cell_size`, answering `CSI 14 t` and `CSI 16 t`, and filling the PTY's
pixel fields so `TIOCGWINSZ` agrees) and inline-graphics support
(`graphics`, adding `4` to DA1 or answering kitty's `a=q`) are facts about a
terminal, not about an emulator, so there is nothing for us to be truthful
*about* until a test says which terminal it is simulating. Both default to
claiming nothing, which keeps every existing suite where it was.

What makes the declaration legitimate rather than a lie is the failure it
removes. An application that **asks before drawing** is told no, correctly
takes its text path, and its pixel branch then never executes — so the branch
is not unasserted, it is unreachable, and no test can say anything about code
that does not run. That is the same shape as the `?2026` finding: one
unrecognized query was the difference between an unmodified binary being
untestable-by-frame and fully frame-testable. Declining by default is right;
having no way to decline differently was not.

`OSC 52` is the one sequence we **capture** rather than answer. A write
(`OSC 52 ; targets ; base64`) is not a question, and the only evidence a
test could otherwise see is the application's own toast — which proves the
code path ran and nothing about the payload, when the payload is the
behaviour under test. So the decoded most-recent write lands on the
snapshot (`Screen::clipboard`), with the target selections exactly as the
application named them, since writing to the wrong one is a real bug. A
payload we cannot decode — bad base64, not UTF-8, or past the capture
bound — reports as `None` and never as `Some("")`: a test asserting an
empty clipboard must not pass on something we failed to read. Clipboard
*reads* (`OSC 52 ; … ; ?`) are questions, and stay named-but-unanswered
like the rest.

Precision: the emulator stops consuming at each query byte (the same
mechanism as frame boundaries), so a cursor-position report reflects the
cursor *at the query*, not after later output in the same chunk moved
it. Under origin mode (`DECOM`) the report counts rows from the top
margin, as xterm's does, so an application that restores the position
with `CUP` lands where it was; the backend keeps neither the margins nor
the mode where termlens can read them, so the sequence tracker follows
both (#689). A region is set by xterm's rule, which the emulator holds
the backend to, and so are the motions the margins and origin mode stop
or count from (#821); a switch of screens carries the margins, the mode
and the cursor across, as xterm keeps one of each for both screens where
the backend keeps one per screen (#820). Replies are built under the state
lock but written after it is released — the state lock and the writer
lock are never held together.

**Nothing writes to the child on a thread that cannot afford to wait.**
Every write — query replies and typed input alike — is handed to a
dedicated writer thread over an unbounded queue, capped on reply bytes
(below). Typed input carries an acknowledgement channel, so the test
thread applies the terminal's deadline and returns `Error::Write` with the
screen ("the application is not reading its input") instead of blocking
forever; there is no portable way to ask whether a PTY write *would*
block, since `POLLOUT` on a macOS master reports writable and then blocks
anyway. The acknowledgement is waited for in `POLL_CAP` slices with the
terminal looked at between them, because nothing else ends a write the
application exits under: Linux leaves a master write asleep when the other
side closes. Such a send fails as the terminal closes and names the exit,
rather than blaming a program that is gone for not reading (#770). How much
of it went is not said, since what went in may never have been read.

**The writer hands `write(2)` a piece at a time, cut between two keys.** A
blocked write reports no count, so a send written in one piece said nothing
until all of it was in, and one to an application reading slowly failed
blaming it for not reading at all (#907). A piece ends where a key, a mouse
report, a query's reply or a character ends, never inside one: an
application whose read comes between two pieces gets the first alone, and
cut every 1 KiB a burst of arrow keys reached it with an ESC as the last
byte of a read, which many a program takes for the Escape key (#916). The
first pieces of a burst are the large ones, 2 KiB and 1.5 KiB, so that a
send still arrives in the reads it would, and the rest are 256 bytes. Where
an application lets more pile up than one read can find (4,095 bytes on
Linux) the kernel cuts at that place, wherever it falls, as it does in a
real terminal. Each send is acknowledged as soon as its own last byte is
out, whatever is queued behind it in the same burst: a key the application
had read already ran out its deadline, and failed, over the replies after
it (#944).

**What a send that gives up says of the application rests on when it was
last seen to read.** That is when input went in that a full queue could
take for no other reason. What an empty queue takes in at once says nothing:
counted as progress, it made a program that never read one that reads
slowly, at any deadline of 150 ms or less (#919).

- On Linux the thread polls the master for room and writes when there is
  some, since a write that blocks there is let on only once 16 to 20 KB
  more have been read: at a byte every millisecond, long past the default
  deadline. Nobody is woken as room appears, so it looks again and again,
  at most 50 ms apart. The queue counts as full once a read would find
  4,095 bytes (the slave's `FIONREAD`) and there is still no room, or after
  50 ms without room, which is the rule in canonical mode, where the count
  is of whole lines. With pieces of the sizes above a full queue has room
  again after 300 bytes have been read, and then after every 512 (measured
  on Linux 7.0).
- On the other Unixes the write blocks. One held up for 50 ms, or past what
  any queue holds (4 KB on macOS), counts as one into a full queue.
- On Windows ConPTY takes input in whether or not the application reads it
  (a program that never read took 800 KB in a second), so there the send
  says only that the input was still going in, and how much went.

The application counts as reading for a quarter of the deadline after it
was seen to, for twice as long as that read took to make room, or for half a
second (no longer than the send waited), whichever is longest. An idle macOS
runner left up to 340 ms between two reads of an application that sleeps for
20 ms after each. The send then says that it reads more slowly than the
deadline allows, how many of its bytes were written and, when none were, how
many are queued ahead of them.

The thread writes through a duplicate of the master, so that the PTY
layer's own writer can stay with the terminal and close under the
lifecycle lock (§2). Where there is no descriptor to duplicate — Windows,
where portable-pty exposes none — the thread is handed that writer itself.
It used not to be started there at all, so every send was written on the
test thread with no deadline, and every reply on the reader thread, under
one lock; a full ConPTY input pipe would have hung the test and stopped
the drain behind it (#771).

Which failures are errors and which are panics is a deliberate split, not
an accident of history. `send`/`send_str`/`paste`/`click`/`drag`/`scroll`
and the mouse's step-by-step calls all return `Result`, because *whether
the child is still there to receive input* is a fact about the run,
discovered at runtime, and a test may legitimately want to handle it.
`Key::F(13)` still panics, because there is no thirteenth function key on
any terminal and never will be: that is a mistake in the test's own
source, and the same category as indexing a slice out of bounds.
Environmental failures are errors; impossible arguments are panics.

Replies go to that same thread, fire-and-forget: writing them from the
reader thread would block whenever the application stopped reading its
input; the drain would stop, the child would then block writing into a
full output buffer, and the harness would deadlock itself with no test
input involved.

**The queue is unbounded, capped on undelivered reply *bytes*, and the writer
coalesces everything queued into one burst.** That shape is the third
attempt, and the two it replaced are worth recording, because each was a
plausible invariant that turned out to be the wrong one.

One slot per *reply* filled at 64 answers. A startup batch of 200 probes lost
27 with nothing blocked anywhere — confirmed by spacing the same queries a
millisecond apart, which answered all 200. So the source comment claiming a
full queue meant the application had stopped reading was simply false; the
reader was outrunning our own writer.

One slot per *read* fixed that on a fast machine, where a batch arrives in a
single read. On a slow one the application's writes dribble out, the same 400
queries arrive in hundreds of reads, and 64 slots ran out again — 235 of 400
on a loaded macOS runner, at the same number twice, which is what a fixed
ceiling looks like rather than a race.

Slots were never the thing worth bounding. What must be bounded is memory, so
that is what is: an unbounded channel with a 1 MiB ceiling on queued reply
bytes. The reader therefore can never block on the hand-off — which is the
constraint that rules out backpressuring it at all, since a blocked reader
stops the drain and deadlocks the harness — a real application is never
shorted, and a hostile one still cannot grow memory without limit.

A discard is now rare, which moves the diagnosis: an application that
genuinely never reads leaves its answers *stuck in a blocked write* rather
than dropped, so both are counted — a lock-free pending count the writer
clears only once bytes are actually out — and the next wait's error names the
total. An application seen to read in the last half second is not said to
be one that does not: its replies wait behind input it is still
reading, such as the rest of a send that gave up, and the error says that
(#942).

**How much of that is knowable depends on the terminal mode, and one mode
on Linux hides it.** In raw (non-canonical) mode, which is the mode of every
application that reads its replies, a write into a full terminal input queue
blocks, on Linux as on macOS: the stuck replies stay in our writer, so they
are counted, and the next wait's error names them. Measured on Linux 7.0, a
raw-mode application that never read took 1,800 to 3,200 six-byte replies
(11 to 19 KB) before its queue was full, the fewest where each came in by
itself, or 19,499 bytes of one long send; and once it did read, every reply
arrived. In canonical mode Linux's `n_tty` driver instead *discards* input
once its buffer (`N_TTY_BUF_SIZE`, 4 KB) is full: the write succeeds, the
kernel throws the bytes away, and nothing distinguishes that from delivery.
We cannot report what we were never told, so on Linux a canonical-mode
application that never reads produces a timeout carrying the screen and no
reply count; it can later read 4,095 bytes, about 680 replies, and the rest
are gone. Past either limit the application has to read as it asks, exactly
as it would against a real terminal.

**What the application left unread is counted at a timeout, where it can
be (#790).** Input an application has stopped reading sits in the
terminal's input queue, and a wait then timed out on a screen that read as
an application drawing nothing in answer: one outside suite blamed the
harness for keys queued behind a stalled read. The master cannot see that
queue — its `FIONREAD` counts the other direction, and with 100 bytes
queued it and `TIOCOUTQ` read 0 on Linux — and the slave's `FIONREAD`
can. So a timeout opens the slave by name (`O_NOCTTY`), asks, and closes
it, and the note says "the application left N bytes of input unread" when
the count is not zero. termlens keeps no slave descriptor past that one
call, since one would hide the EOF every exit is read from, and after the
close the master still sees it. The count is the kernel's answer to "how
much would a read return now": every queued byte in raw mode, query
replies included, and only complete lines in canonical mode, up to what
the line discipline's read buffer holds. On Linux that is 4,095 bytes:
n_tty's buffer is `N_TTY_BUF_SIZE`, 4 KiB, and input past it waits in the
tty's own buffers, where `FIONREAD` does not look. A raw-mode program that
read nothing was sent 5,000 and then 10,000 bytes, the kernel took them
all and the program read them all later, and both were counted as 4,095,
which the note gave as the whole. So at 4,095 the note says "at least
4095 bytes". Linux is measured, macOS reads `FIONREAD` from its terminal
queues too and CI's leg runs the test that holds the count, and everywhere
else the note is left out, never guessed: the other Unixes are unmeasured,
and ConPTY keeps typed input on its own side of the pipe.

`XTGETTCAP` is answered from a table of capabilities the crate actually
implements, and every entry was checked against the code that implements it
rather than copied from a terminfo file — the key capabilities are literally
the bytes `send` writes for the key in the cursor-key mode the application
has set at the query, SS3 forms under DECCKM as xterm answers them, so an
application that reads them and then matches incoming input against them
matches what we send (#831). Each key is known by its terminfo and its
termcap name (`kcuu1` and `ku`, `kend` and `@7`), as `colors`/`Co` and
`name`/`TN` are. Anything else gets
the explicit "unsupported" reply, which is the half that matters: a
capability we guessed at would be believed, while a refusal lets the
application decide instead of wait. One request may ask for many names,
and each gets a reply of its own. They are read up to 4096 bytes, more
than 500 names; past that the whole ones are answered and the next timeout
names the request, since the rest get no reply (#932).

Whatever remains unanswered (DECRQSS, XTGETXRES, the `CSI t` reports other
than the text-area and pixel sizes, …) is recorded, and the next wait
timeout names it: "the application queried the terminal (`^[[14t`) and
received no answer" — a hang becomes a diagnosis. The record keeps eight
distinct shapes and counts the rest, each once; the most recent query is named
whatever came before it, and the note claims a cause only when no output
arrived in a later read than that query. `answer_queries(false)` mutes the
responder for tests that need a silent terminal; the diagnosis still
works.

A question that is in none of those tables stood in `Screen::unsupported()`
and not in the timeout, so the application looked as if it hung by itself
(#993). A longer table would only move the edge, and nothing in a sequence
tells whether it is a question. But an application that waits for an answer
writes nothing after it. So where the output *ends* in a sequence that
nobody carried out, a timeout names it: "the last thing the application
wrote was `^[[?4m`, which termlens does not carry out; if it waits for an
answer to that, none will come". It stays an "if", and a mode or a
notification that comes last is named too: of 19 installed programs,
`vim -u NONE` ends its first picture with that question and goes on without
the answer.

### On Unix termlens starts the child itself

portable-pty opens the PTY, but on Unix it no longer starts the child. Its
`spawn_command` closes every descriptor above stdio between fork and exec,
and one of them is the close-on-exec pipe through which std reports a
failed `exec`. When the program exists but cannot be executed, the child's
write into that pipe failed and std aborted the child. `spawn` then
returned `Ok` with a process already dead of SIGABRT (#563; upstream,
wezterm/wezterm#7893). The usual causes are a missing `#!` interpreter (a
`\r` left by CRLF line endings counts), a missing dynamic loader, and an
argument list over the kernel's limit.

`src/spawn.rs` builds the command portable-pty 0.9.0 would build, and has
two ways to start it:

- **`posix_spawn`**, where the C library can do all of it in one call: glibc
  2.34 or newer. No code of the test process runs in the child then.
- **`fork` and `execve`** everywhere else (macOS, musl, an older glibc),
  through `std::process::Command`.

Both give the child the same:

- **Resolution** finds the same file by the same rules. `./x` and `../x`
  are looked up in the working directory alone, and a bare name along the
  child's `PATH`, each entry taken from the working directory. There a
  candidate must pass `access(X_OK)` and must not be a directory. `sub/x` is
  looked up in the working directory first and then along `PATH` (#592).
  `argv[0]` is the name as given.
- **The working directory** is the test process's unless the builder names
  one, and a child is never started anywhere else. portable-pty gives way
  to the child's `HOME` when the directory it is handed is not there; here
  that is an error, on every platform, also for one deleted since the
  builder looked. The test process's own directory can be deleted while it
  is in it. It has no name then, and is handed over as `.`, so the child
  inherits it as `std::process::Command`'s does (#935).
- **The environment** is the same: the inherited one unless `env_clear`,
  less `COLUMNS` and `LINES` (§5), plus the `SHELL` that portable-pty fills
  in from the login shell when the process has none, then termlens's pins
  and the test's own variables.
- **The session** is the child's own, with the PTY as its controlling
  terminal. Seven signals go back to their defaults and the mask is emptied.
  portable-pty's umask step is left out, because it acts only on a umask
  termlens never sets.
- **Descriptors** above stdio do not reach the program. `posix_spawn` closes
  them. After a `fork` they are marked close-on-exec: a successful exec
  closes exactly what portable-pty closed, and a failed one still has std's
  pipe to report through.
- **A script without a `#!` line** is run by `/bin/sh`, as in every shell.
  The kernel does not execute such a file (`ENOEXEC`). Nor does it execute
  an empty one or a program for another processor, and the C library's
  `execvp` hands those to the shell too: a binary then ended in a syntax
  error, and an empty file with exit code 0. So termlens looks at the
  beginning of the file (#1002). The shell gets it only when it is not empty,
  has no NUL byte in its first line, as every binary has, and names no other
  interpreter.

A unit test in `spawn.rs` starts one probe each way, and once through
portable-pty, and requires the same answers about argv[0], signals,
directory, environment, descriptors, umask, process group and controlling
terminal. A portable-pty release that changes its own spawn fails that test
instead of drifting apart from this one.

**Why not `fork` everywhere (#1003).** A forked child has a copy of the test
process with one thread in it. A lock that another thread held at that moment
is held there for ever. The child used to list its descriptors with memory
from Rust's allocator. In a test binary whose allocator takes a lock, as a heap
profiler's does, the child could wait for that lock without end, `spawn` for
the child, and every other terminal for `spawn`. What runs in the child now
takes no such memory: the strings are made before the `fork`, `close_range`
marks the descriptors in one call, and where the kernel has no such call the C
library's `opendir` lists them.

`fork` is also slow in a large process, because it copies the page tables, and
every other start and end of a terminal waits for it. Measured in a debug
build, on Linux with glibc 2.43:

| Memory the test process holds | `spawn` with `fork` | with `posix_spawn` |
|---|---|---|
| next to nothing | 2.1 ms | 1.4 ms |
| 100 MB | 3.9 ms | 1.4 ms |
| 300 MB | 8.4 ms | 1.4 ms |
| 1 GB | 29 ms | 1.4 ms |

The error names the culprit where the kernel's errno would point at the
wrong file. `ENOENT` for a script that is plainly there means a missing
`#!` interpreter, which is named. For a binary it means a missing loader.
`EACCES` from an interpreter that cannot be run names the interpreter, and
for a file without its executable bit says that.
`EACCES` for a path that is not a regular file says what the path is, a
directory (#839) or a named pipe, and such a path is never opened to look
for a `#!` line: opening a named pipe waits for a writer, and the spawn
holds the lifecycle lock (#951). A failure before the exec, such as a NUL
in an argument or a directory that cannot be entered, reads as std reports
it, with the directory named in the second case.

Reporting the exec has a price. Either way returns only once the exec has
happened, and holds the lifecycle lock until then. On a machine whose
security software inspects every exec, it is held for the length of that
inspection.

**When `posix_spawn` is not used.** Three things are looked at:

- Two of the calls it takes are newer than the glibc that Rust itself asks
  for: `posix_spawn_file_actions_addchdir_np` (2.29) and
  `posix_spawn_file_actions_addclosefrom_np` (2.34). They are looked up at
  run time. A binary that named them would not even start on an older system.
- Under qemu's user mode, which `cross test` uses, and under valgrind, a
  program that could not be executed is reported as started. So one that
  cannot be (`/dev/null/x`) is tried, once in a test process. Unless that
  gives the one right error, `fork` is used for all.
- A program named by a descriptor (`/proc/self/fd/9`) is not found, because
  the descriptors are closed before the exec. It is started with `fork`. Any
  other error of `posix_spawn` is the answer, since nothing was started.

One difference is known. With glibc 2.34 to 2.37, and where a sandbox refuses
`clone3`, a program started with `posix_spawn`, by anybody, finds the C
library's two internal signals (32 and 33) ignored. No effect is known.

**Why not on macOS.** Its `posix_spawn` has a flag for a session of the
child's own too. But its kernel makes that session after it has opened the
child's files, and only a session's leader gets a controlling terminal by
opening one. The child would have no controlling terminal: no Ctrl-C, and no
hang-up when the terminal closes. (From the source of its kernel,
`exec_handle_file_actions` and `setsid_internal` in `kern_exec.c`.)
`tests/posix_spawn.rs` shows what a program gets from it on either system, and
fails on macOS the day that changes.

The slave is opened by name (`tty_name`, `O_NOCTTY`), because portable-pty
does not expose its own handle. Three cases still go to portable-pty
unchanged:

- a process whose children the kernel reaps, because SIGCHLD is ignored
  or carries `SA_NOCLDWAIT`, where only the `fork` is left. std panics when
  it cannot reap a failed exec, and every wait fails there anyway;
- a bare name that is not on `PATH`. portable-pty's diagnosis is what
  termlens has always reported, word for word. Any other name is a file,
  however that file stands, so its exec reports the OS's reason. Until then
  `target/debug/app` was said to be missing from `PATH`, which was never the
  place to look (#631), and a file behind a locked directory not to exist
  (#1002);
- a slave that cannot be named or opened.

These are the old behaviour, not new risk. On Windows ConPTY reports a
failed `CreateProcess` itself, and portable-pty spawns the child as before.

termlens's own descriptors are all close-on-exec, the second writer it
duplicates from the master included. One window remains, and it belongs to
the PTY layer. `openpty` creates the pair without close-on-exec, and
portable-pty marks it a moment later. A child that another thread of the
test process forks inside that window inherits the PTY. If it holds the
slave, that terminal reports no EOF until the child exits. It is measured
at a few in a thousand concurrent spawns, and only alongside processes the
test starts itself.

### Windows: ConPTY renders, and that decides what is claimed

`portable-pty` gives the same four layers a ConPTY backend, and the crate
builds and runs its suite on `windows-latest`. But ConPTY is a terminal
emulator of its own standing between the child and layer 1: it renders the
child's bytes into a screen and re-emits *its* rendering, and `portable-pty`
creates it without `PSEUDOCONSOLE_PASSTHROUGH_MODE`. Measured with
`tests/conpty_probe.rs` (twenty-one sequences in, six out verbatim):

- **Eaten:** DA1, OSC 10/11, XTGETTCAP, DECRQM, mouse and focus mode sets,
  kitty and sixel payloads, HTS/TBC. The responder never sees the question,
  so the answers it is configured to give — `Graphics`, `background_rgb`,
  `cell_size` — cannot reach the child.
- **Reordered:** a DEC 2026 update arrives as `?2026h ?2026l` *then* the
  content. A frame is the bracket, so `wait_frame` sees frames that never
  contain what was drawn. Screen assertions yes, frame assertions no.
- **Rewritten but equivalent:** SGR split and reordered, OSC 2 as OSC 0, DEC
  Special Graphics already translated to UTF-8, a tab as `CUF`, an OSC 8
  link with an id ConPTY chose.
- **A preamble every child gets:** `CSI 6 n`, `?9001h`, `?1004h`, a title of
  the executable path, `?25h`. Two of those bind the harness: the console
  does **not start the child until the `6n` is answered** — the responder
  answers it as it would any query, which is why the harness runs there at
  all — and `?1004h` means `focus_events()` is true from the first byte.
- **Child exit is not EOF.** The output pipe stays open until the console is
  closed, whoever has exited. Every liveness decision reads EOF off the
  master on Unix, so on Windows the reaped child plus the drain grace is the
  signal instead, once the reader has caught up with the output
  (`EXIT_CLOSES_THE_TERMINAL`, `ExitWatch`).

Each test a row above makes impossible is `#[cfg_attr(windows, ignore)]`
with that row as its reason; `docs/LIMITATIONS.md` carries the user-facing
list. The `windows` workflow re-runs the probe and the whole suite on
demand, and the `windows-check` gate keeps the build compiling from a
Linux runner.

## 2. Wait semantics

Every wait runs under the terminal's **default deadline** (builder
`timeout`, 5s default) or a per-call one: each `wait_*` has a `_for` twin
(`wait_until_for`, `wait_frame_for`, `wait_idle_for`, `wait_stable_for`,
`wait_exit_for`, and `wait_until_matches_for` with the `regex` feature), as
do `snapshot_after` (`snapshot_after_for`) and `resize_and_wait`
(`resize_and_wait_for`), so one known-slow step does not
force its deadline on the whole suite. There
is deliberately no unbounded wait: a hung TUI in CI must produce a readable
failure, not a 6-hour job timeout. On expiry the error **embeds the full
screen dump** — a CI log alone answers "what was the app showing?".

A wait looks at its deadline under the state lock, the one the reader
applies output under, and `screen()`, `resize` and a send take it too. The
reader takes it again as soon as it has read more, and a `Mutex` is not
fair: the thread that just let go of it wins against one asleep on it. An
application that kept the reader busy, on a 300x100 grid in a debug build
with a hundred small updates a second, kept a one-second wait for up to
fourteen (#910). So the monitor (`wait.rs`) counts the threads that want the
state, the ones a change has just woken included, and the reader lets them
have it first. It stands back for 5 ms at first, since a machine too busy
to run them by then still needs its PTY drained, and for longer, up to
80 ms, each time it has passed them over. The hand-over costs a flood of
output 3 to 7% in a release build.

A predicate runs with that lock held, so nothing one can reach may take it.
A `Recorder` can be reached, since a test may end the recording with the
screen it waited for, and it took the lock to leave the terminal: such a
wait hung past every deadline (#914). A recording has a lock of its own,
which the reader takes with the state's held and never the other way
round, and with the frames it keeps what `stop` says of a recording that
has none. The terminal holds it weakly, so it is gone when the `Recorder`
is.

- `wait_until(pred)` — re-evaluates `pred` on a fresh snapshot whenever the
  reader delivers bytes (condvar notification), with a 50ms poll cap as a
  missed-wakeup backstop, and returns the snapshot it accepted (#982). An evaluation holds the state lock the reader
  needs for every read, so once one costs 5 ms or more the next waits for
  as long as the last took, then looks at the screen as it is by then
  (#854): evaluating keeps to at most half the lock's time. At
  1000x1000, about 90 ms a snapshot in release, that is what lets one
  full-screen paint be waited through in 1.7 s rather than 13, when the
  reader got one 8 KiB read in per snapshot, on a machine where the paint
  takes 0.95 s to arrive with no wait at all. So a wait costs under twice
  what the application takes to write, and `tests/large_grid.rs` holds it
  to a multiple of that, not to a time, since the writing is the
  machine's. An ordinary screen is not spaced at all: below 5 ms the
  reader still gets 8 KiB in every 5 ms, and spacing only moved when a
  wait answers — on Windows, where a timed sleep can last a scheduler
  tick, it made `resize_and_wait` answer on ConPTY's repaint of the old
  screen in 9 runs of 200, against none in 240 without. The wait still
  evaluates every screen it stops on, and the last before its deadline.
  Fails fast with `Error::Eof` the moment the PTY closes while `pred` is
  false: more waiting can never succeed. When rows
  have scrolled off the top, both errors say how many, and how many of them
  the history kept (#955), and point at `full_text`, or at `scrollback(n)`
  for the rest — a content predicate cannot see them and neither can the
  embedded screen, so text printed and then scrolled away in one burst
  otherwise reads as text the application never printed. The note is
  conditional on purpose: the predicate is an arbitrary closure, so the
  wait cannot know what it was looking for, only what is true.
- `wait_frame(pred)` — evaluates `pred` **only on complete frames**. The
  sequence tracker recognizes DEC private mode 2026 (`CSI ?2026 h/l`,
  including multi-mode lists); the reader splits each chunk at every
  frame end and snapshots the screen *at that instant*, so the predicate
  sees exactly the frame as the app finished it — even when the same read
  already carries the next frame's opening bytes. It **returns the frame
  it matched**, so the assertion lands on the instant the predicate saw
  rather than on a `screen()` taken afterwards, which can already be a
  newer state.

  The last **8** completed frames are retained, and each call scans —
  oldest first — only those *newer than the frame it last returned*. That
  one cursor gives both properties that matter: a burst arriving in one
  read is assertable step by step in the order the application drew it
  (asking backwards fails, so the sequence is enforced rather than
  merely available), and a frame cannot satisfy two waits. A frame
  completed before the call but never yet returned *is* still matched —
  deliberately, so a fast application cannot slip one past you between
  two waits — but a *superseded* frame no longer can, which is what makes
  `send(key); wait_frame(old_state)` fail instead of passing on stale
  content. A `resize` that changes a dimension advances the cursor too: a
  frame drawn at the old size is not the repaint that answers the new one.
  Nor is the frame of an update open when the resize lands: the
  application finishes it before it handles `SIGWINCH`, so it was begun
  at the old size however late it ends. The reader marks the frame that
  ends it, and a `wait_frame` steps past that one; an update a hard reset
  closes without a frame leaves the next frame offered (#836). An
  application that repaints for the new size inside the update it had
  already begun needs one more frame, since termlens cannot tell that
  repaint from one drawn at the old size.
  A resize to the size the grid already has is a no-op — no `SIGWINCH`, no
  repaint — and leaves the cursor where it was.

  Honest caveat: a burst longer than the retention bound drops its
  oldest frames. A frame the ring drops before the read that completed it
  ends is never offered, since waits look between reads, so its snapshot
  is not built: the reader counts the frames still ahead in the read, and
  a flood of updates on a large grid costs the newest eight snapshots a
  read rather than one per frame, under the lock every wait needs (#900).
  A recorder keeps every frame, so with one attached each is built. A
  frame is one *completed* update — an End that closes a
  Begin we saw, so the `?2026l` in a defensive mode-reset string is not a
  repaint, and a Begin inside an open update is no new one, as kitty
  takes it for a no-op, so a frame's span and count run from its first
  Begin (#838) — and a Begin/End pair that changed nothing still counts,
  since the count is of repaints rather than of changes. An app that never
  emits a synchronized update makes the timeout error say so and point at
  `wait_until`. An app that began one and has not ended it, stalled on a
  read or on a query's reply, is named as that instead, as `wait_idle`
  names it (#837); so is `Recorder::stop`'s refusal.
- `wait_idle(quiet)` — resolves when **no bytes for `quiet`** AND the
  stream does not end mid-escape-sequence (or mid-UTF-8-character) AND no
  synchronized update is open (a begun-but-unfinished DEC 2026 repaint is
  by definition mid-update), and returns the screen as it then is. What the
  quiet time counts from is below. The sequence conditions come from a
  minimal tracker (`emu/seq.rs`) — not a VT parser, just enough state to
  answer "did the stream stop inside an update?". EOF counts as idle. An
  application that opens an update and never closes it therefore times out
  here, and the message says exactly that instead of "waiting for 100ms of
  output silence", which reads as nonsense against a quiet terminal. A
  stream that went silent inside an escape sequence or a UTF-8 character
  is named the same way, the sequence as the tracker captured it, its
  first 24 bytes (#772).
  **This is a heuristic**: silence is evidence of a finished render, not
  proof. Prefer `wait_until` on visible content, or `wait_frame` where the
  app uses synchronized output.
- `wait_stable(quiet)` — resolves when the **picture on display** has not
  changed for `quiet`, no cell, cursor or size, and returns the screen that
  held still. What resets the clock is the difference:
  bytes for `wait_idle`, changes here. A bell, a cell rewritten with the
  glyph already in it, a query answered — output that changes nothing —
  keeps `wait_idle` from ever seeing silence and is invisible here. (Bytes
  are the only thing that can change the grid, so the last byte before a
  look bounds the last change.) EOF counts as
  still, the screen returned is the newest observation of the picture so
  its counters are current, and the heuristic caveat is the same. A
  snapshot holds the lock the reader needs, so output can wait unread
  while one runs: on a grid whose snapshot cost more than `quiet`, the
  wait returned a screen still being painted, its own snapshot the only
  quiet it saw (#893). So the bytes the reader holds when the picture is
  found still are waited for, and the picture counts as still only if they
  leave it so. Bytes taken in after that look are not waited for: output
  that never pauses always has some held, and a bell rung in a loop must
  still settle. `wait_idle` does not count as silent while the reader
  holds any. Snapshots are spaced as `wait_until`'s evaluations are, once
  one costs 5 ms or more, so a paint of a large grid can be waited
  through.

  What is on display is not always the grid. While a DEC 2026 update is
  open a terminal shows the screen from before it began, and that is what
  the wait looks at, compares and returns (#918). An application that
  repaints without a pause is inside one at almost any moment, and where
  an update is several reads long the grid is half painted at nearly every
  look: judged by it, a 120x200 screen repainted sixty times a second never
  settled. The emulator stops at each Begin, and while a wait watches, the
  reader keeps the screen of that moment: the last frame, where nothing was
  drawn since, or a snapshot, unless the same read ends the update too. The
  bells rung inside it are counted on that screen, as no terminal holds
  them back. To settle inside an update the wait must have seen the
  application go on ending them, with a frame completed since the picture
  was first found still for long enough, and no other seen since then, not
  even in passing. One begun before that and never ended looks exactly like
  the next of them until no frame follows, and is waited for until the
  deadline. A timeout, here and in `wait_idle`, blames an open update only
  if it may be such a one: open for `quiet`, or with no update ended since
  the wait began.

  Between two snapshots the reader watches for change (#899). Each look
  leaves it a copy of the picture, every row as vt100 renders it and a few
  rows cell by cell, and before it applies more output the reader compares
  what has been on display until then with it. A picture that changes and
  changes back between two looks is seen that way, while a repaint of the
  same one compares equal. But most ends of a read are the middle of a
  larger repaint, since one gives no more than the PTY holds, 4,095 bytes
  on Linux, and a wait that took each for a change never settled on an
  unchanging screen of 120x40 redrawn on a timer (#909). So there are two
  kinds (`stillness.rs`). Where the application *paused*, nothing having
  come for 2 ms, or for a moment behind a query whose reply it may be
  waiting for, it has left on display what is there, and another picture is
  a change. On Windows that takes 25 ms, as conhost sleeps for 8 ms between
  two drawings, by a clock that may tick only every 15.6 ms: the parts of
  one repaint came 8 to 24 ms apart, most of them within 10 on
  `windows-latest`. Anywhere else another may be the first part of a
  repaint, or one of two pictures in turn, faster than there is ever a
  pause. The pauses tell which. The picture has held still if no other was
  there for `quiet`, or if its pauses make up seven tenths of the time from
  the first of them, `quiet` or longer, to the end of the last. Two
  pictures in equal turns never reach that, even if the reader misses every
  pause of the other: two turns of one and one of the other between them
  are two thirds, and more turns are less.

  How long the application paused must not depend on the reader. So while
  a wait watches, it takes in all there is, up to 16 KB, before it applies
  any of it, and again (`poll`, with no time to wait) behind every 512
  bytes it applies and every look that held it up (`intake.rs`). Each piece
  of output is then known to have come after the last time there was none,
  however long it lay there before it was applied. Asked for only once a
  whole read was applied, a picture shown for 6 ms was missed in a debug
  build at 120x40, and the wait settled on the one before it. What comes
  without a pause in between is applied as one read, up to the 8 KB one can
  bring: the reader takes the lock and compares for each, and with one for
  every ten bytes written it fell behind a page that did not change, which
  took half a second to settle. And a look ends with a read of less than
  512 bytes, since an application that writes a byte at a time has always
  written one more. Windows reads a pipe that cannot be asked, and there a
  pause is a read that had to wait for as long. After a pause the whole
  picture is compared. In the middle of output only the size, the cursor
  and, cell by cell, the cursor's row and the last rows a change was found
  in are, and the whole, up to the first row that differs, once three times
  what the last whole comparison cost has passed. Compared at every read, a
  300x300 grid in a debug build slowed the reader until its reads of output
  that never pauses were all full, all one length, and all ended inside the
  same escape sequence, so the wait never found the stream outside one. A
  row renders from its own cells, without the wrap carried from the row
  above, so an unchanged picture never compares different. A frame
  completed and replaced within one read is not compared, whether or not a
  recorder has it built (#926). What the watch does not see is in
  LIMITATIONS.
- `snapshot_after(pred)` — `wait_until(pred)`, then `wait_stable` with a
  fixed 100ms window, returning the settled screen: the three rules below as
  one call, for the common case of "wait for the app to show X, then snapshot
  the whole screen". Both halves run under the deadline, each on its own.
- **What the quiet time of these three counts from**: the last change (for
  `wait_idle` the last byte) or the last input, whichever came later. Quiet
  from before the call counts, so a screen that has held still for long is
  taken at once. Quiet from before an input does not (#988): the three
  returned at once after a key on a screen at rest, with the picture from
  before it, and a snapshot of that was accepted once and then passed for
  good. An input is whatever a test sends: a key, text, a paste, the mouse,
  the focus, a signal. A resize starts the clock again too.
- **And it does not begin before the program has drawn something** (#988).
  The screen of a new terminal holds still as well, so a program that took
  longer than `quiet` to its first text was recorded blank. Drawn means what
  can be seen: a character other than a space printed or an image shown at
  any time, a coloured cell, or the cursor away from the top left and not
  hidden. A title, a mode, a clear or blanks are nothing drawn: the console
  that is part of Windows carries a clear out by painting every row, and
  leaves a hidden cursor on the last one. Once the program has ended the wait
  does not ask, and EOF ends it as before. A timeout says "the program has
  drawn nothing since it was started". Of the 38 places in 21 public projects
  that settle (2026-12-22), none depended on ending before the first drawing,
  and two asserted on a screen from before an input.
- `wait_exit()` — asks `try_wait` after 1, 2, 4 and so on up to 20 ms.
  The reader thread knows sooner: a program that ends closes its terminal. So
  it wakes the wait as it meets the end of the output, and the questions then
  come after 20 µs, 40 µs and so on (`ExitPoll`). The wait returns 0.1 to
  0.3 ms after the program's end, where it took from 0.7 to 20 ms (#1008).
  Two kinds of systems keep the old steps. On Windows the output does not end
  with the program. And where a start is a `fork` (macOS, musl, glibc before
  2.34), terminals that end sooner make more starts meet, which slows each of
  them down. There 300 terminals on 12 threads, every third with 5,000 rows of
  history, took 2.1 s before, and 1.6 s with the faster drop described below.
  On a busy machine it was 3.8 s before and 4.3 s after. The wake-up gained
  nothing in either case. With `posix_spawn` they take 0.7 s, and 1.3 s on the
  busy machine.
  Then it waits until the screen shows all that the child wrote. EOF says so,
  right after the exit where nothing else has the PTY open. A descendant
  that does holds it back, and gets 500ms (`DRAIN_GRACE`) for output of its
  own. After that the wait lasts, up to its deadline, until the reader has
  once caught up with the PTY: all the child wrote is in there by the time
  it is reaped. The grace alone returned the screen of some moment before
  the end where the reader was further behind, as it is by seconds with many
  frames on a large grid in a debug build (#921). The reader says that it
  takes bytes in before it does, so bytes that are neither in the PTY, which
  `poll` tells, nor held are on the screen. On Windows nothing tells what is
  in the PTY. There the reader has caught up once nothing has come for 50 ms,
  or once two of its reads that far apart have come back with room to spare:
  conhost draws some sixty times a second, so by then it has drawn what the
  child wrote last.
  A descendant that writes on and on never lets it, so the wait also ends
  once as much has been applied as can have been written by the reap: what
  the reader had taken in, and what a PTY and one read hold (`on_its_way`).
  Where the deadline cuts it short, the next call goes on waiting. Idempotent
  via a cached status.

`Drop` kills + reaps the child unconditionally (unless already reaped):
tests never leak zombies, including on panic. A child the kernel reaped,
where the test process ignores SIGCHLD, counts as reaped: nothing is
signalled, `wait_exit` says why there is no status, and `signal` refuses
(#630).

On Unix `Drop` stops the child's process group, not the child alone
(#714). The child is a session and group leader (`setsid`), so its pid is
the group's id, and a member that ignores SIGHUP, a `nohup`ed helper or a
background job that traps it, ignores the kernel's hang-up as the session
leader exits too and would run on, on a PTY nobody holds. The group is
hung up; whatever is left of it once `HANGUP_GRACE` is over gets SIGKILL;
then the child is reaped. `signal` still reaches the child alone.

A group id is safe to signal only while nobody else can have it. Linux gives
a number away once nothing uses it as a process, group or session id. The
child holds its number until it is reaped, as a zombie too, so on Linux
`Drop` reaps nothing before the last signal (it polls the exit with
`waitid(WNOWAIT)`). It signals nothing if the child was reaped before: by
`wait_exit`, or by the kernel where SIGCHLD is ignored. Where SIGCHLD is
ignored and the hang-up itself ends the child, the kernel reaps it in the
middle of the drop. What was there before the hang-up, and ignored it, is
killed all the same (#774), because such a process holds the number. It is
known by its pid and its start time, and nothing less proves that the number
is still the terminal's (`Session::is_the_childs`). That no process has the
number does not: in a sandbox with 700 process numbers, all in use, it went
to a program that made a session of its own, started two helpers and ended,
and 5 of 720 drops killed such helpers (#1008). So a helper that the program
starts only as it is hung up is left alone in this one case.

The number can also go to a later child of the test process itself, such as
the program of another terminal. `waitid` answers for that one then. So the
child too is known by its start time, which is read right after the start
(`ChildId`). In the same sandbox, dropping a terminal whose program had ended
killed the other terminal's program, 7 of 7 times, and `signal` reached it as
well. Only Linux has this check.

An error that says how the program ended looks at its status the same way,
and leaves it where it is (#996). The first try took it with `try_wait`, and
so the drop after a failed wait signalled nothing any more: a helper that
ignores the hang-up, started by a program that then failed, stayed behind in
5 of 5 runs, and no test noticed. A program that exits closes its terminal a
moment before it is a zombie, so the first error gives it up to 100 ms; the
ones after it look once. What can still be said of a program is one of four
things, in the same words in every error: it has ended with an exit code, or
by a signal, or something else took its status, or it closed its terminal and
is still running. A wait that runs out of time says it only of a program that
has ended. Its terminal is open then, so a helper must have it.

The grace is for a program's SIGHUP handler, which may save its state, so
it lasts until nothing in the group is left running, not until the child
has exited (#920). Where a shell started the program (`sh -c 'app; true'`,
a wrapper script), the shell is the child and dies of the hang-up at once,
and the kill used to follow within milliseconds. On Linux the drop waits for
the processes it found in the session before the hang-up, zombies left out.
Once those are gone, it always looks at the session again. A handler can
leave the saving to a helper and exit, and where the program had been alone
in its session, the drop used to spare itself that look and killed the helper
within a millisecond (#1009). Elsewhere there is no such list, so the child
is reaped as soon as it has exited and the group asked for with signal 0
until it is empty; from then on it is the other members that hold its id. A
member that ignores the hang-up makes the drop take the whole grace.

`SIGCONT` follows each SIGHUP, as the kernel has it when a terminal closes. A
stopped program handles a signal only once it goes on. So its handler never
ran, and it was killed when the grace was over (#1000). Between the two the
drop asks whether the group still has its number, because the hang-up can have
ended it.

A program that the test process may not signal, such as one that `sudo`
started, has to be hung up by its terminal (#1000). `kill` answers "not
permitted" for it. The child is asked about alone as well, with signal 0,
because a group takes a signal if anyone in it may get it. Nobody needs a
permission to close the terminal, so the drop then closes it before it waits,
and not after. Each such drop used to wait two seconds in vain and to leave a
zombie. Three things have to come before that wait:

- The lifecycle lock is given back. The reader thread takes it to close its
  copy of the master, and the kernel hangs up only when the last copy closes.
- The writer's queue is ended. The writer thread has a copy too, for as long
  as anybody could send it something.
- The other groups of the session are hung up, and killed after the grace like
  any others.

The reader looks for a drop every 50 ms, so this drop can take that much
longer than others. A program that ignores the hang-up as well cannot be
stopped by anybody here: the drop gives up after two seconds (LIMITATIONS).

On Linux the other process groups of the child's session are hung up and
killed with it (#835). A shell with job control, every interactive one
and `sh` after `set -m`, starts each job in a group of its own, and the
kernel's hang-up as the session leader exits reaches the foreground group
only, so a job that ignores SIGHUP was never a member the group kill
reached. The drop asks the kernel for the session of every process that
`/proc` lists, with `getsid`, before the hang-up and again after it. That is
one call for most processes, where their `/proc/<pid>/stat` takes three, and a
text to write and to read: a drop with both looks takes 0.9 ms in a debug
build on a machine with 540 processes, where one with a look at the files took
4.3 (#1008). And the kernel answers for the numbers that `kill` takes. The files
need not: in a sandbox with process ids of its own that shows the `/proc` of
the system outside, they led the hang-up to a program that had nothing to do
with the terminal (#1009). Three details:

- `getsid` is asked again after `getpgid`. A helper that leaves the session
  between the two, with `setsid`, has a group of its own that is not the
  drop's to signal.
- A sandbox can refuse `getsid`. If it does so for the child itself, the files
  are read after all, provided that they are about the processes this one
  sees.
- A look can miss a helper that forks all the time: it is gone when it is
  asked about, and its successor was not listed yet. So the child's group is
  killed even if nobody was found in it. One that takes a new group each time
  can still get away (LIMITATIONS).

macOS would list the session through `sysctl` with `KERN_PROC_SESSION`;
that is not done, and elsewhere such a job is neither waited for nor
killed, and outlives the drop (LIMITATIONS).

### `screen()` is the live grid, frames or no frames

`wait_frame` is the only frame-gated observation in the crate. `screen()`
returns the grid as it stands, and "as it stands" can be **inside** a
repaint — for an application that brackets every repaint in DEC 2026
exactly as intended, just as much as for one that never heard of
synchronized output. Open an update, paint row 1, and a snapshot taken
there has row 1 and nothing else. The application did everything right
and still gets the pre-2026 failure mode.

This is deliberate, and the alternative is worse. Serving the newest
*complete* frame from `screen()` while an update is open would mean that
a `wait_until` predicate could match content the following `screen()`
does not show — the predicate reads the live grid, so it sees the
half-painted row that the substituted frame lacks. Disagreeing with your
own predicate is a nastier failure than tearing. And the torn read is
positively wanted in one case: an application hung mid-repaint is
diagnosed by seeing the half-painted grid, which is why timeout and
`Error::Eof` screens keep showing it.

So the honest answer is three routes to a frame-consistent screen, each
matching a way of waiting:

| you waited with | use |
|---|---|
| `wait_frame` | the `Screen` it returns — the matched frame, complete by construction |
| `wait_until` | `wait_stable` after it, and the `Screen` it returns: inside an open update that is the screen from before it, as a terminal shows; or `wait_idle`, which does not return inside one, and the `Screen` it returns |
| `snapshot_after` | the `Screen` it returns — predicate, then stillness, in one call |
| neither | a predicate naming the last thing the app paints, so its truth implies the repaint finished |

### The three rules for race-free waits

`wait_until(pred)` guarantees exactly one thing: every byte up to and
including the ones that made `pred` true has been processed. Nothing in
the byte stream marks where a repaint ends, so the predicate can fire on
a half-painted screen — **including half a row**. The first real user hit
exactly that (the [termlens-demo coverage
study](https://github.com/vyncint/termlens-demo/blob/main/docs/TERMLENS-COVERAGE.md),
§2):

```rust
t.wait_until(|s| s.contains("NORMAL"))?;      // status bar, last row
assert!(t.screen().contains("Tasks 1/10"));   // the SAME row — still in flight
```

This failed roughly 2 runs in 15 under parallel load: `NORMAL` had
landed; ` Tasks 1/10 …`, the rest of the same row, was still crossing
the PTY. Three rules make such waits deterministic:

1. **Put everything you wait for into one predicate, and assert on the
   screen that the wait returns.** A `Screen` is one consistent instant; two
   waits are two instants with a race between them, and so are a wait and the
   `screen()` after it. The fix for the failure above is race-free by
   construction:

   ```rust
   let s = t.wait_until(|s| s.contains("NORMAL") && s.contains("Tasks 1/10"))?;
   assert!(!s.contains("Loading"));
   ```

   The returned screen is the one the predicate accepted, so it answers for
   everything drawn up to there. What is drawn later belongs into the
   predicate: on the screen that `NORMAL` alone accepts, `Tasks 1/10` is
   still in flight.

2. **Wait on the last thing painted.** Before snapshotting a whole
   screen, wait on the **final** thing the app draws — the rightmost
   text of the bottom row, or the cursor's resting position
   (`s.cursor() == (row, 0, true)`) — never a line drawn midway. Which
   text is "last" is a property of *your app's* render order; termlens
   cannot tell you. Waiting on an early marker and snapshotting is a
   race at chunk boundaries; the stress workflow found exactly that in
   our own suite.
3. **Let the screen come to rest before you compare all of it.** A snapshot
   asserts on cells the test never named, so no targeted predicate can cover
   it; take it with `snapshot_after(pred)` or `assert_screen_snapshot!`,
   which wait for the predicate, then for 100 ms without a change, and use
   the screen that held still (`wait_stable` is that settle on its own).
   Stillness is a heuristic (silence ≠ proof of a finished render — see
   above), and it is the honest tool for the job. `snapshot_after(pred)` is
   all three rules as one call: the predicate, the settle, and the screen it
   settled on.

**A note on `wait_frame`: it removes the torn-frame race, and the predicate
still has to say what you mean.**
This is not a fourth rule, since it asks for nothing the three do not. An
application that brackets its repaints in DEC 2026 synchronized updates
lets `wait_frame` evaluate predicates only on complete frames, so half a
row can never match — but a predicate true of frames you did not mean
returns one of them. `send(key)` then `wait_frame(|s| s.contains("MENU"))`
hands back the oldest not-yet-returned frame showing a menu, which can be
the one painted *before* the key. Name what the key changes, in that one
predicate. The frame you get carries its own `repaints()`, so how far
behind the live screen it is can be checked rather than assumed.

### The resize that nobody hears

An application hears of a new size only once it has a handler for
`SIGWINCH`. Before that the signal is ignored, which is its default, and
nothing keeps it. crossterm installs the handler at the first `event::poll`
or `event::read`, a moment after the first screen in most programs, and a
test that waits for that screen and resizes at once can fall into the gap.
The program then does not draw at the new size until something else makes it
draw, and the wait fails after its full time: 40 of 5,133 runs of a ratatui
program on a busy machine, and none of 5,959 where the test first pressed a
key and waited for its effect (#1014). So do that before the first resize. A
timeout with nothing read since the resize names this as a possible reason.
The fixtures close the gap themselves (#292), as any such program can: one
`event::poll(Duration::ZERO)?` before the first draw.

### The resize stale-frame trap

One predicate for everything has a non-obvious failure mode after `resize`.
The emulated grid resizes immediately — but its *content* is still the old
frame, merely clipped or padded to the new geometry (the backend reflows
nothing), until the application handles SIGWINCH and repaints. Both halves
of this predicate are true of the **stale** frame:

```rust
t.resize(50, 20)?;
t.wait_until(|s| s.cols() == 50 && s.contains("tasks (10)"))?;   // ← matches old content
```

`s.cols() == 50` holds from the moment `resize` returns, and the
clipped old frame still says `tasks (10)` — the wait resolves before
the app has repainted at all. Wait for something only the
post-SIGWINCH frame can show — content that needs the new width, a
complete status bar on the new bottom row — or use `wait_frame` where
the app emits synchronized updates, which is safe here when the size
actually changes: `resize` advances the frame cursor, so only a frame
begun and completed *after* the resize can satisfy the wait. A resize to the size
the grid already has is a no-op, and the frame the application last drew
is still the current truth.

`resize_and_wait(cols, rows, pred)` is the resize and the wait in one call,
for any application: its predicate is asked only once the application has
drawn on the grid after the resize — written a printable character or shown
an image, a repaint of exactly what was there included, or changed a cell's
text or style, a clear included — so on Linux and macOS the stale frame cannot
satisfy it. A read is not enough. Output that draws nothing, a cursor hidden,
a mode set, a query, the start of a synchronized update, leaves the stale
frame on the grid: asked after any read, the predicate passed on that frame
whenever an application hid its cursor or asked where it was before it
repainted (#788). The counts it compares against, of reads and of printed
characters, and the grid the resize left are taken under the lock that
resizes, as the frame cursor is, so no read falls between them. After a
no-op resize the screen as it is answers, as for `wait_frame`. It does not
make the rule above optional. It returns the first screen the predicate holds
on, and the rest of the repaint may still be on its way: with a program that
draws its size first, `contains("60x15")` alone gave a complete screen 18
times in 100, and with the text of the last row in the predicate too, or with
`resize` and `snapshot_after`, 100 times (#1013). And what is drawn after the
resize is not always drawn for it: an application that paints on its own can
paint the old layout before it handles `SIGWINCH`.

**What was written before the resize is applied before it (#989).** When the
resize comes, the end of the application's output can still be in the PTY, or
with the reader. It was applied afterwards, and so a frame that was complete
before the resize passed for the answer to it, for `wait_frame` and for
`resize_and_wait`: at 80x24 in 12 to 20 of 20 runs, and on larger screens in
nearly all. A resize now waits until that output is on the grid. It knows by
the rule that `wait_exit` has for the output of a program that has ended:
nothing is left in the PTY and the reader holds nothing, or as many bytes are
applied as can have been written by then. Where nothing is outstanding that is
one look, and no wait.

It waits for a second at most. A debug build took up to 46 ms for two frames
at 300x100, and up to 360 ms on a busy machine. Beside an application that
draws frame after frame without a pause it would take 1.7 seconds there, and a
fifth of one at 80x24. Then the resize goes ahead, and an old frame can follow
it.
On Windows a resize does not wait at all: nothing says there whether output is
left, and ConPTY draws the old screen again in any case. (To ask the PTY how
many bytes it holds, with `FIONREAD`, is no help: Linux leaves out those that
are still in its own buffers.)

On Windows the stale frame comes back as output that draws. ConPTY repaints
the screen itself after a resize, with the text from before it, so output
arrives even when the application draws nothing, and a predicate the content
from before the resize satisfies passes on that repaint. Measured on `windows-latest` (run 45393517904): a program
that ignores the resize satisfied `contains("READY")` with the text it had
drawn before it, where Linux and macOS time out. ConPTY also applies the
resize on a thread of its own and lays out what it relays at the old width
until it has (#499). A predicate naming what only the new layout shows holds
on every platform; one the stale frame also satisfies holds only on Linux
and macOS, and there only where the application paints in answer to the
resize.

### The instant-exit caveat (macOS PTY teardown)

A child that **writes and exits within its first milliseconds** races the
platform's PTY teardown: on macOS, bytes still buffered in the kernel when
the slave side closes can be discarded, and teardown can even surface as a
signal-death instead of the real exit code. Stress-testing found this at
roughly 1 in 80 instant-exit spawns under load. termlens narrows the window
as far as userspace allows — the reader thread is attached *before* the
child is spawned — but cannot close it.

The deterministic pattern (used throughout our own suite): make the child's
last action a `read` on stdin, assert on its output, then send Enter and
`wait_exit`. Real TUI applications are unaffected — they live far longer
than the window and exit on request.

Related, and fixed inside the library: macOS tears PTYs down with
`revoke()` and recycles PTY device numbers immediately, so with concurrent
terminals one thread's teardown could revoke another thread's *freshly
opened* PTY and kill its child at birth (~1/800 spawns under CI load; the
same suite ran 100/100 on Linux). termlens therefore serializes every PTY
lifecycle edge — open+spawn on one side, the close of each master
descriptor on the other, the responder threads' duplicates included —
behind a process-wide lock (`PTY_LIFECYCLE` in `terminal.rs`). The lock is
held for an open and a spawn, or for a close; steady-state I/O never
touches it. Stopping a child is not an edge: it happens before the lock is
taken, while the terminal's master is still open and its device cannot be
recycled. It used to be one, and portable-pty's kill sleeps in 50 ms steps,
so every spawn in a test binary waited out every drop (#589).

### Scrollback

A `Screen` carries the rows that have scrolled off the top, so content the
application handed back to the terminal stays assertable:
`scrollback_rows()`, `scrollback_text()`, and `full_text()` — history
followed by the visible screen, which is the assertion an author actually
writes when the application moves content between a live region and
native scrollback as it runs. Every other query on `Screen` (`contains`,
`find`, `cell`, `text`) is visible-screen only, unchanged.

A line deleted from the first row of the main screen (`CSI H`, `CSI M`)
scrolls off like any other: xterm's `DeleteLine` saves it, and vt100 saves
only what `SU` and a line feed move, so the emulator hands vt100 the `SU`
that leaves the same screen (#952).

Two design constraints shaped this. First, **a snapshot is a fixed
observation**: history is copied inside `process`, while bytes are being
consumed, and no `Screen` ever depends on parser state read later. Second,
**snapshots are taken on every wait evaluation**, so history is materialized
once per chunk that scrolled rather than per snapshot, and is kept as shared
text rather than cells — a thousand rows of styled cells per snapshot would
dominate the cost of every wait, and history is asserted on for its
content.

Below the retention length the history only grows, so a chunk that
scrolled nothing costs one length check. A hard reset (`RIS`, `ESC c`) is
the exception: it rebuilds the screen and empties the history, so the feed
is split at the reset byte — the rows that scrolled before it are captured
while vt100 still holds them, and the capture after it sees an empty
history, which is what re-syncs the mark (#391). An entry to the
alternate screen splits the feed the same way, since from that byte every
accessor reads the alternate grid and the main screen's newest rows are out
of reach until it is back (#622). The exit splits it just after its final
byte, so the main screen is read back before anything scrolls it: a taller
resize while it was hidden pulled rows back out of its history, and new
rows scrolling off in the same feed would cancel that in the length (#682).
A resize while the alternate screen is up reaches the main grid too, out of
sight, so the emulator puts the main grid on display for it (`CSI ? 47 l`,
which in vt100 switches grids and nothing else, and `CSI ? 47 h` after) and
copies and captures as if the main screen were up:
a row the resize pushes is read at its own width, and a row it pulls back
and pushes again is read again (#678). Bytes cannot be fed inside a
sequence, so a resize that arrives while a read has left one open is still
settled on the exit.
At the length, vt100
evicts from the front and its length stops changing, so growth is no
longer visible there — and the rows cannot say it either, since
consecutive identical rows are ordinary output. vt100 reports each row it
drops off the front through its `on_scroll` callback, though, so the
emulator counts them (`emu/unhandled.rs`) and copies only the rows past
the ones it already holds, at the bound as below it. It used to read the
whole window again at the bound, on every chunk. That read was at the
screen's width of the moment, so after a narrower resize it cut every
retained row to the new width (#671). Now each row is read once, whole.
Reading changes no row, either. The crate vt100 shows its history through a
view that has to be moved there, which widens the rows in it and clears
their wrap flags (#620); the copy gives the rows themselves. Measured
on 50,000 lines through an 80x24 screen, release build, end to end: 40 ms
with retention off and 84 ms with the default 1,000-row history, which
re-reading the window had taken to 90 ms.

That count also says how many rows have scrolled off in all, which the note
of a failed wait gives beside the number kept (#955). `RowLog` adds up the
rows it drops at the bound and those vt100 had dropped before they could be
copied, every one with `scrollback(0)`, and a `Screen` carries the sum with
its history. A row that a taller screen pulls back leaves the count, being on
the screen again. ED 3 and RIS take nothing from it, as they take nothing
from the copy, and rows that scroll off the alternate screen are never in it,
since no history is kept of that.

A recording is a snapshot for every frame, each with the history as it
stood, so a row the terminal has dropped lasts for as long as a frame has
it. The rows that only the frames still hold count against `record_budget`
with the frames' cells, as the cells that take as much memory (#922): a row
of 80 columns is 80 cells where styles are kept, 4 to 6 KB, and two or three
as text, 0.1 KB. That is found at each frame without a look at the rest of
the history: the log counts the rows it lets go of (`RowLog`), a row that has
left never comes back, and so the rows let go of since the last frame are
those that no later frame can have.

History is text unless the builder asks for styles (`scrollback_styles`),
in which case the scrolled rows are captured as cells too; the knob's
rustdoc carries the measured cost. `Screen::locate` searches grid then
history and names the region.

Two limits are documented rather than papered over: history is bounded, so
a longer run drops its oldest rows; and resize does not reflow, so rows
keep the width they were captured at — a decision, recorded on
`Terminal::resize`, not an omission. The record needed to reflow exists —
the backend reports which rows soft-wrapped, and `Screen::row_wrapped` and
`Screen::logical_text` read it for the visible grid — but history is
captured as text without it, and re-laying a thousand rows out on every
resize is a cost no assertion has asked for; the other honest option,
discarding history on resize, would cost a suite that exercises a
responsive layout everything it had asserted on. Rows captured
after a resize have the new width, so `full_text()` can hold both
geometries, and says so where a caller meets it. A change of *height*
moves the main screen's rows the way xterm does (vt100 0.18): a shorter
screen with the cursor on its last row pushes its top rows into history,
and a taller one pulls the newest back onto the grid — where they leave
the history, so no row is on record twice. A taller screen moves down only
by the rows the history holds, as xterm's `ScreenResize` does, and grows
below for the rest; vt100 counts every row that ever scrolled off, and
termlens resizes it in two steps so it adds no blank rows above the text
(#684). The main screen behind the alternate one goes by its own cursor
and its own history all the same, where xterm trims it by the cursor on
display and saves nothing of it: following that would lose text a test may
still ask for (#966). RIS and ED 3 (`CSI 3 J`, which `clear` sends) empty
the terminal's own history; the rows already retained survive both, since
a record that forgets what a test may still assert on is worse than one a
real terminal would have cleared. ED 3 empties it from the alternate
screen too, as in xterm, where the saved lines are the terminal's and not
a screen's: vt100 empties the history of the grid on display, so the main
grid is put there for it, as for a resize, and a taller resize finds no
erased row to pull back (#954). The alternate screen accumulates no
history at all (vt100 gives the alternate grid none), which is what makes
retention safe to default on for full-screen TUIs.

## 3. Snapshot text format (spec)

`Display for Screen` produces:

```
size: 80x24  cursor: 2,3
╭──────────────────────────────╮
│ repoatlas                    │
│ > main.go                    │
╰──────────────────────────────╯
```

Rules:

1. Header line first: `size: <cols>x<rows>  cursor: <row>,<col>` — two
   spaces between the fields; cursor coordinates are `row,col` zero-based.
   A hidden cursor renders as `cursor: hidden` (TUIs hide the cursor
   deliberately; snapshots should say so).
2. Then the grid **verbatim**, one terminal row per line, top to bottom.
3. **Trailing whitespace is stripped per line** (snapshot files stay
   readable and diff-able), but blanks are *preserved inside* the `Screen`
   grid, so `cell()`, `row_text()`, and `find()` coordinates are unaffected.
   Whitespace is Unicode's (`str::trim_end`), so a no-break space or an
   ideographic space the application drew at the end of a row is stripped
   with the padding; "Reading it back" says what that costs.
4. Wide characters occupy their real columns: the character appears once;
   its continuation cell contributes nothing to the text but does count
   for column arithmetic (`find` returns true terminal columns). The
   columns are the emulator's, character by character — a ZWJ family is
   two wide cells, not one cluster — and an emoji-presentation selector
   (U+FE0F) makes the emoji it follows two columns, as vt100 0.18 lays it
   out. Releases before 0.11.7 gave such an emoji one column and the text
   does not say which wrote it, so the reader widens it unless the row
   then would not fit, and reads that row the earlier way. A row an
   earlier release wrote with room after the emoji therefore reads at the
   later layout (#723): every cell after the emoji is one column right of
   where its writer drew it, while the row's `styles:` spans and the
   header's cursor keep their column numbers, so each lands one character
   left of what it marked. `⚠️` and a red `ERR ok` written by 0.11.6 read
   with the span `1-3` on the emoji's second half and `ER`, and the cursor
   it left after `ok` on the `k`. No rule can tell the layouts apart — a
   span or a cursor that only makes sense narrow hints at one, and is no
   proof — so the JSON is the format to keep where an old file's columns
   matter. `tests/compat/0.11.6/vs16-styled-after` pins the reading.
5. Styles are text-invisible by default; `Screen::with_styles()` opts in.
   Its rendering is the plain `Display` output followed by a blank line
   and a `styles:` block:

   ```
   styles:
   1: 0-8 fg=4 bold; 12 reverse
   3: 0-79 bg=#1e1e2e
   ```

   One line per row containing any non-default cell, ascending; each line
   is `<row>: <spans>` with spans joined by `; `. A span is an inclusive,
   0-based column range (`start-end`, or just `start` for one column)
   followed by style tokens in fixed order: `fg=`, `bg=` (indexed colors
   as decimal, RGB as `#rrggbb` — the token `Color`'s `Display` writes and
   `Screen::parse` reads), then `bold`, `dim`, `italic`,
   `underline`, `blink`, `reverse`, `conceal`, `strikethrough` — SGR order,
   which is the order the original five were already in, so an existing
   span's tokens are unchanged unless the cell carries one of the three
   attributes added in 0.4. Default-styled spans are omitted entirely —
   absence means default — so a highlight moving rows diffs as exactly
   two lines. A fully default-styled screen renders `styles:` followed by
   `(none)`, so the snapshot itself records that styles were asserted.
   Wide-character continuation cells participate in spans like any other
   cell.

   `Screen` itself compares as **the same observation** (`PartialEq`/`Eq`):
   cells, cursor, size, and every piece of out-of-band state including the
   cumulative counters. Two visually identical snapshots either side of a
   bell are unequal, because they are different moments. The text format is
   deliberately blind to all of that — so comparing `to_string()` output is
   style-blind, and `with_styles()` is the rendering to compare for "looks
   the same".

6. **Out-of-band terminal state is not part of the text format.** The
   window title (tracked by termlens itself from `OSC 0`/`OSC 2` — the
   vt100 backend does not expose it), the alternate-screen flag, and the
   input modes (bracketed paste, application cursor, mouse tracking) are
   captured with every snapshot and read through plain accessors —
   `Screen::title`, `Screen::alternate_screen`, `Screen::bracketed_paste`,
   `Screen::application_cursor`, `Screen::mouse_mode`, `Screen::mouse_modes`,
   `Screen::focus_events`, `Screen::clipboard`, `Screen::cursor_shape`,
   `Screen::cursor_blink`, `Screen::links`. Keeping them out of
   the rendering means existing snapshot files stay valid, and state
   assertions read as ordinary predicates:
   `wait_until(|s| s.alternate_screen())`.

   Two of those are the terminal holding a fact **on the application's
   behalf**, in the same sense the alternate-screen flag is. `DECSCUSR`
   (`CSI Ps SP q`) sets the cursor's shape — a bar for insert, a block for
   normal — and the parameter carries the blink rate along with it, so the
   two are reported apart: they are one parameter and two facts, and a test
   usually wants only one. "Never asked" is a third state and is reported as
   itself: a terminal's default usually *is* a block, but a program that
   stopped emitting the escape is not a program that asked for one. This is
   also what makes the *restore* assertable, which is the half that ships
   broken — a program that switches the cursor and never switches back
   leaves the user's terminal wrong after exit, exactly as one that never
   leaves the alternate screen does.

   A hard reset (`RIS`, `ESC c`) returns the cursor shape to the terminal's
   default and closes any open hyperlink span, because a real terminal's
   power-on state holds neither. It deliberately does **not** clear the
   title, the clipboard, the bell count or the link log: the first is a
   window property `RIS` does not restore in xterm, and the rest are records
   of what the application emitted rather than state the terminal still
   holds. `DECSTR` (soft reset) follows xterm's, which resets less than
   `RIS` in both directions: it resets cursor keys, the cursor's
   visibility and shape, the attributes, the character sets, insert mode,
   the margins and origin mode, and homes the saved cursor, and it keeps
   bracketed paste, the mouse modes, focus reporting, the tab stops and the
   alternate screen (#687). vt100 implements none of it, so the emulator
   replays the resets as sequences vt100 does implement, then moves the
   cursor back where the reset found it, since vt100 homes it on a margin
   or origin reset and xterm's soft reset moves no cursor.
   `docs/LIMITATIONS.md` keeps the exact list.

   `OSC 8` hyperlinks are **captured**, on the same grounds as `OSC 52`
   below: a link changes no cell, its label renders as ordinary text, and
   the URL therefore exists nowhere a content predicate can reach. A test
   asserting that a TUI linked an issue or a file passes identically against
   one that emitted no link, or linked the wrong target. `Screen::links`
   reports each span with its URI, its `id=` (so spans that are one logical
   link can be grouped) and the text it wrapped. Two bounds keep it honest
   rather than merely bounded: the span log evicts oldest-first, so an
   application that redraws its links every frame still reports the current
   frame's; and a label that runs past the capture bound is reported as
   *unknown* rather than as a prefix, since a prefix of the wrong length is
   a wrong answer. A span the application never closed is reported open —
   in a real terminal every character written afterwards joins it.

   The same slot holds four **cumulative counters**, for behaviour that by
   definition leaves the grid unchanged: `Screen::repaints` (completed DEC
   2026 updates — repaints, not changes, so one input becoming four
   repaints is catchable), `Screen::bells` (a `BEL` in ground state; the one
   closing an `OSC` string is punctuation and the one inside a DCS-class
   string is payload), `Screen::visual_bells` (`ESC g`, a flash rather than a
   beep, counted apart so the two are assertable separately), and
   `Screen::graphics` (kitty and sixel payloads
   transmitted, by protocol and total bytes). Monotonic on purpose: a test
   takes a delta around an action rather than resetting a gauge. Counting a
   graphics payload is not rendering it and claims nothing — DA1 goes on
   declining both protocols, which is why an application that transmits one
   anyway is worth catching.

   Those counters count **images**, which is not the same as counting
   escapes, and the difference is not a detail. The kitty protocol caps a
   payload at 4096 bytes and continues with `m=1`, so every image of
   consequence arrives in several escapes and the continuations carry `m=`
   and none of the image's facts; and `a=d` deletes an image rather than
   sending one. Counted per escape, a 4.9 KB chart read as two pictures and
   a teardown read as a third — so "how many images did this frame send?",
   the question that distinguishes a diffing painter from one that re-sends
   the year, could not be asked. `GraphicsBuilder` joins the chunks and
   classifies the action; `deletes` is counted separately, because an
   application that takes down what it drew and one that draws twice as
   much are opposite behaviours. Only a kitty escape continues an upload. A
   delete arriving mid-upload aborts it, as the protocol requires, and so do
   a sixel and `RIS`: the upload is then no image, though its bytes still
   count, and the escape that interrupted it stands on its own. `DECSTR`
   leaves an upload alone, as kitty's does (#587).

   The payloads themselves land on the same slot, as `GraphicsSeen::payloads`.
   This is the position `OSC 52` already takes and for the same reason: a
   transmission is not a question, the only other evidence is the
   application's own output, and the payload is usually the behaviour under
   test. What each one states — format, compression, id, declared pixel size,
   declared cell extent — is parsed from the control block; *where* it landed
   is the one fact that lives in the grid instead, so the emulator stamps the
   cursor position at the terminator. That is why `process` now feeds the
   parser in pieces: the tracker runs a byte ahead of the grid, and a
   placement read before the grid caught up would be the position from before
   the whole read. The position at the terminator is the image's top-left
   corner, stamped before anything moves the cursor. A terminal that speaks
   the protocol then does move it, and the emulator follows the one the test
   declared (`graphics()`, with `cell_size()`; #588): kitty puts it on the
   placement's last row, one column past its right edge, wrapping to the
   next row past the screen's and scrolling past the bottom margin, unless
   `C=1`, a nonzero `U=` or a nonzero `P=` says otherwise; xterm, with sixel scrolling on as it
   is by default, puts it on the image's last text row and leaves the
   column. A terminal declared without the protocol ignores the escape and
   moves nothing, which is the default. The cursor is moved with sequences
   fed to the grid, so a scroll it causes reaches history like any other:
   line feeds and a cursor-forward for kitty, `SU` and `VPA` for sixel,
   where line feeds down to the image's last row would scroll too little.
   xterm scrolls at each `-` in the data for the row after the image so far,
   and at the end for the image's last (#929), so the meter that measures
   the stream counts them. Past a scroll region's bottom margin, where line
   feeds stop on the margin, kitty leaves the cursor below it, on the
   image's last row (#697): a `VPA` fed after the line feeds puts it there,
   vt100 taking that row as absolute whatever the margins say.

   Decoding sits behind the `decode` feature and runs on demand, never as the
   bytes arrive: a suite that only asks whether an image went out should pay
   neither the inflate nor the dependency (zlib, for kitty's `o=z`). It is
   still not rendering — a `Bitmap` is handed to the test and never
   composited onto the grid, so nothing termlens reports about the screen
   changes because an image was decoded. Retention is bounded like scrollback
   (4 MiB and 512 payloads by default, `TerminalBuilder::capture_graphics`),
   and a recording keeps no more image data than that across its frames,
   each of which holds the log as it stood: it drops its oldest frames,
   reported, to stay within it (#855). A payload past the bound reports `None` data and refuses to decode
   with `DecodeError::NotCaptured` rather than handing back a prefix that
   would decode into a plausible-looking wrong picture. `f=100` (PNG) is
   refused for the same reason a guessed query reply is: termlens carries no
   image codec, and inventing one answer is worse than naming the gap.

   Per-frame **cost** is the one observation that does not fit a snapshot: a
   `Screen` is an instant, and a performance line is a series. So
   `Terminal::frame_timings` keeps one `FrameTiming` per repaint — the span
   between the application's own DEC 2026 markers, and the printable
   characters written inside them — bounded at 512 and independently of the
   eight frames `wait_frame` retains, because a timing is three words where a
   frame is a whole grid. Both ends are stamped at the byte carrying the
   marker rather than when the read arrived, so a burst delivered in one read
   is still timed per frame. The span is measured through a PTY and therefore
   includes the application's write pacing: it is a trend to watch, not a
   render benchmark, and the rustdoc says so where someone would otherwise
   assume otherwise.

   All of it lives behind one `Arc` on `Screen`. `Screen` is embedded in
   every `Error`, so its size is load-bearing: the counters alone pushed
   `Result<T>` past clippy's `result_large_err` threshold, and the `Arc`
   took `Screen` from 80 bytes to 40 while making a clone one refcount bump
   instead of a field-by-field copy.

The `insta` feature (default) re-exports `insta` and ships
`assert_screen_snapshot!` so the snapshotting insta version can't drift
from the one the macro targets.

### Reading it back

`Screen::parse` (0.10.0) is the reader for everything above: it accepts
what `Display` and `with_styles` write — the header, the grid, and
optionally the blank line, `styles:` and its spans — and shapes they never
write, each read as its canonical form (its rustdoc lists them):

- **whitespace** — `\r\n` line ends; any whitespace, or none, between the
  header's size and `cursor:`, after `cursor:` and at the end of the
  header; any number of blank or whitespace-only lines before `styles:`,
  or none, and between span lines; whitespace at the end of `styles:` and
  of a span line, at the start of a span line, before its `:`, between a
  span's tokens, and around the `; ` between spans;
- **numbers** — the size, the cursor, a span's row and columns and a
  colour index are read as Rust reads an unsigned integer, so a `+` sign
  and leading zeros are accepted, and a hex colour may be upper case;
- **spans** — a row's spans split over several lines, rows in any order,
  `(none)` among them, a range written `0-0`, a token repeated or out of
  order, and a span with no token.

Spans apply in the order they are read, each setting the whole style of
the cells it covers, so where two overlap the later one's style replaces
the earlier one's rather than adding to it (`0: 0-1 bold; 1 italic` reads
column 1 as italic, not bold and italic), and a span with no token resets
its cells. What stays fixed is the frame: the header starts `size: `, a
span line's row is followed by `: ` and its spans are separated by `; `,
and an unknown token, a malformed number or colour, a span past the grid,
or text after the grid that is not a `styles:` block is an `Error::Parse`
naming its line. The tolerances stay because STABILITY promises that a
file any release from 0.10.1 wrote parses in every later one, and a
hand-edited snapshot may hold any of them; refusing one now could stop
such a file reading. The `termlens` CLI is built on it: `diff` and
`render` take saved screens, so a snapshot outlives the test run that
produced it.

The round trip is exact **for what the format carries**. A parsed screen
renders to the same text, with the same `styles:` block, and `diff`s empty
against the original. It is not `==` to the original, and rule 5's last
paragraph is why: equality is "the same observation" and the text format is
deliberately blind to most of it. What does not survive is exactly what the
rules above never wrote down — an erased cell and a written blank are one
character either way; whitespace of any other kind at the end of a row, a
no-break space (U+00A0) or an ideographic space (U+3000) the application
drew there, is stripped by rule 3 and comes back as blank cells, U+3000 as
the two it covered (#724); the out-of-band state, the title, the mode
flags, the counters and the history, comes back default; and a hidden
cursor's position is not recorded, so `cursor: hidden` parses back to a
hidden cursor at `0,0`. `diff` reports none of those as a difference, which
is the same claim from the other side: the text format is the *picture*,
and two screens that render alike are the same picture. For `diff` a cell
that holds only whitespace is a blank wherever it sits, as it is on a
terminal, so a no-break space inside a row does not differ from a space
there either, though the text keeps it; `Cell::contents` tells the two
apart, and so does the JSON. One header releases before 0.11.2 wrote
does not render back as written: a visible cursor at `col == cols`, the
pending-wrap column (#401), reads onto the last cell, as the JSON reader
reads it, so the header comes back one column left (#643). And two rows
releases before 0.11.7 wrote render back as written but are not the
picture their writer saw: a VS16 emoji with room after it reads two
columns wide, as rule 4 says, so it differs from its own JSON twin (#723);
and a wide character a resize stranded can read whole, or another one can
read stranded in its place, since the text does not say which lost its
second column — "The JSON shape" below says which readings it takes
(#782).

The header's row count is what decides where the grid ends — not a search
for the `styles:` marker — so a grid may hold the words `styles:` or
`(none)` as ordinary content. The one ambiguous input is a snapshot whose
trailing blank rows were trimmed by hand *and* which carries a styles block:
its block falls inside the declared row count and is read as content.
Content wins on purpose, because a wrong row of text shows up in a diff and
a silently dropped one does not.

The JSON shape below is the format for the other job — carrying a `Screen`
whole, out-of-band state included, so that reading it back gives one that
compares `==`.

### What a reader skips, and what it does not

The format proper begins at the `size:` header and ends with the grid or
the `styles:` block. `Screen::parse` accepts that, with the tolerances
listed under "Reading it back"; anything else is an `Error::Parse`
naming its line. termlens itself writes two things
*around* a screen, and its own reader, the `termlens` CLI, skips both:

- **Above:** the insta header, `---` / `source: …` / `---`, which a `.snap`
  file carries over the content that was snapshotted.
- **Below:** the trailer `termlens inspect` wrote to stdout before 0.11 —
  `--- exited: … ---`, `--- still running … ---` (both forms),
  `--- waiting for the program failed: … ---`. Since 0.11 the trailer goes
  to **stderr** and stdout carries the screen alone, so `termlens inspect
  prog > file` saves a screen `diff` and `render` read back (#340); the
  CLI still drops exactly those three shapes when they are the last line of
  a file and lie past the rows its header declares, where a 0.10 `inspect`
  printed them after every row, so a file it saved reads too. Nothing else
  trailing is skipped: a grid row that merely begins with `---` is content,
  and so is a last row that reads exactly like a trailer, as on the screen
  of a program that runs `inspect` in its own terminal, saved without its
  `styles:` block.

The split is deliberate. The library reads the *format*; the tool knows
its own *wrappers*. A consumer parsing a file with `Screen::parse` sees
the strict format and nothing else, and the list of decorations is the
CLI's to extend.

### The JSON shape (`serde` feature)

With the `serde` feature a `Screen` serialises to JSON, and the CLI reads
that JSON back as a saved screen — so it is a persisted artifact, and it
is specified here next to the text format (#329). Format **1**:

```json
{
  "format": 1,
  "cols": 30, "rows": 4,
  "cursor": { "row": 2, "col": 4, "visible": true },
  "cells": [ [ { "contents": "m", "style": { … }, "wide": false, "wide_continuation": false }, … ], … ],
  "state": { "title": "", "alternate_screen": false, … }
}
```

- `format` — the shape number, first. A file without it was written by
  0.10 and *is* format 1; a reader that meets a number it does not know
  refuses the file and names both numbers rather than reading as far as
  the fields line up. A new number is a new stability candidate or a
  major version, never a silent change.
- `cols`, `rows` — the geometry, in the terminal's order: at least 1 and
  at most 1000 each, as a terminal's is (#582, #583).
- `cursor` — three named fields. A hidden cursor keeps its position here
  (`"visible": false`), unlike the text format, where `cursor: hidden`
  drops it; `Screen::diff` treats a hidden cursor's position as not part
  of the picture either way. A `col` equal to `cols` — the pending-wrap
  position releases before 0.11.2 wrote after a write filled the last row
  (#401) — is read onto the last cell rather than refused, so those files
  stay readable (#375); any other position off the grid is refused with
  both numbers named.
- `cells` — **rows of cells**, `rows` arrays of exactly `cols` objects, so
  a JSON diff reads by row. A cell is `contents` (a string: one grapheme,
  possibly with combining marks; `""` for an erased cell and for the
  continuation half of a wide character), `style`, `wide` and
  `wide_continuation`. A style is `fg`, `bg` and the eight attribute
  booleans in SGR order; a colour is `"default"`, `{"indexed": 4}` or
  `{"rgb": [30, 30, 46]}`.
- `state` — the out-of-band state the text format omits, every field the
  accessors on `Screen` expose: the title, the mode flags, the mouse
  protocol and the tracking-mode set, the clipboard, the counters, the
  cursor style, the links, the graphics record, the scrollback (text, and
  cells when retained), the wrap flags, insert mode, the unsupported
  sequences with their overflow count, the visual bells. The tracking-mode
  set keeps its four mode bits and drops any other, which no termlens
  wrote and which `len()` counted while `iter()` never yielded it. The
  cursor style is `null`, a `DECSCUSR` parameter from 0 to 6, or, where the
  application sent mode 12 alone, 7 for the default shape blinking and 8
  for the same steady (#933).

**A key that the reader does not know** is refused by its name in a cell and
in a style, as an unknown token is in the text format, and skipped in `state`
and at the top level (#991). The cells are the picture. Releases before 0.12.0
skipped such a key there too, and to them two screens that differ in nothing
else are the same. An attribute can therefore be added without a new format
number, by this rule: its key is written only where the attribute is set, as
the text format writes its tokens. A file without it stays readable by older
releases, and a file with it is refused by 0.12.0 and later and not misread. A
format without field names, such as postcard, has no key to leave out: there
the field is always written, as `GraphicsPayload` does it (#766).

Nothing is omitted that a `Screen` holds, which is why reading the JSON
back gives a `Screen` that is `==` to the original where the text format
gives one that only `diff`s empty. Every row must hold `cols` cells and
there must be `rows` of them; a file that does not hold together is an
error, never a screen that panics on its first `cell()`. Both counts are
checked while the grid is read, so the first row or cell past the header's
size is refused before anything after it is read, and a file costs memory
in proportion to the screen it declares, not to its length (#713). A grid
that comes before the header (`jq -S` sorts `cells` ahead of `cols`) is
held to the 1000-per-axis limit until the header is known.

The state is held the same way (#778). The history has no count a file
could be held to — `scrollback(n)` takes any `n`, and a bound on it would
refuse a release's own output — so each row is held instead: to 1000
cells of at most 22 bytes, a terminal's widest row of vt100's fullest
cells, or as text to the 22,000 bytes those come to. The empty row, the
commonest, is one allocation however often it comes. Every allocation
the history takes asks for its room first — the list of rows, each row's
text or cells, each cell's contents — so room the allocator refuses is an
error, not an abort, and room is held back while the history is read so
the error can be built after a refusal. The unsupported
sequences and the links are read to the 32 and the 64 a terminal keeps,
and one past is refused. So the history costs memory in proportion to
the rows it declares: a pointer for an empty one, where the derive spent
about fifty bytes on each three of file.

A cell must also be one a termlens could have written, because the CLI
prints what it reads: a cell carrying an escape sequence drove the
terminal of whoever ran `render --text` or `diff` on the file (#582).
Refused, naming the cell, in the grid and in the retained history alike:

- a control character — C0, DEL or C1 — anywhere in a cell, by the test
  `Screen::parse` applies to a line (#376). vt100 drops every one before
  it reaches the grid;
- printable ASCII after a cell's first character. A cell is one character
  and the zero-width marks after it, and no width table makes ASCII
  zero-width;
- an empty cell marked `wide`, or one whose first character is ASCII
  with no U+FE0F after it. vt100 sizes a cell by its first character, or,
  from 0.18, by the whole cell once a U+FE0F asks for emoji presentation,
  which makes a keycap such as `1️⃣` two columns;
- a `wide_continuation` cell that holds text, or that does not follow a
  `wide` one.

Two kinds of cell a fresh capture would not make are read as written,
because a termlens did write them. Whether a non-ASCII character is a
mark, one column or two is an entry in `unicode-width`'s tables, and the
tables move between releases — 0.2.1 to 0.2.2, both of which vt100 0.16
accepted, moved 197 code points — so a cell another release wrote
correctly can look malformed under this one's; control characters and
printable ASCII are the only widths no release reads from a table. And a
`wide` cell need not be followed by its continuation: vt100 0.16, behind
every release up to 0.11.6, narrowed a row by truncating it, so a resize
that cut a wide character left it in the last column, and widening again
left it before a blank. The text reader reads the same row the same way: a
wide character whose second column would fall one past the edge is that
stranded cell, not an over-long row (#643). So is one that a redraw after
widening left before other text: a row too long at two columns per wide
character, but not at one for some of them, reads with as many as it needs
stranded, the leftmost first (#683) — but one in the first column last,
since no resize strands it, a terminal being two columns wide at least, and
taking it first read every cell, span and cursor after it a column left of
its JSON twin when the writer had stranded a later one (#782). It is still
taken when no other reading fits, so no file that read stops reading. A
row that fits reads with every wide character whole, since the text does
not say one lost its second half; the JSON twin of such a row, which
carries the flags, can then hold the text after a stranded character one
column further left than the text reads it, or, where nothing was redrawn
after it, a blank where the text reads its second column (#782). Both
render back to the same text, and `tests/compat/0.11.6` pins a file of
each shape. A picture of the grid — the ANSI and
HTML renderings, the diff's frame — draws a stranded character as the one
blank its column holds, since its glyph takes two columns in any font, and
the SVG fits the glyph to its one cell (#781).

The compatibility corpus under `crates/termlens/tests/compat/` holds both
formats as written by each release since 0.10.1, and `tests/compat.rs`
holds every later release to reading them (#327).

### Masks

`Screen::mask_rect`, `mask_matching`, `mask_cells` (and `mask_matches` with
the `regex` feature) return a *new* `Screen` with cell contents replaced and
nothing else changed: the size, the cursor, every style, and the two columns
of a wide character (both become the fill; a stranded one has only its
first, which becomes one, and the cell after it is its own, #780) are
preserved, so the masked screen renders in this same format — a masked cell
renders as its fill, a blank fill as the blank a cell renders as anyway —
and its `styles:` block is the original's. That is the whole reason the
masks exist in the crate rather than as a text filter in the snapshot tool:
a filter over the rendering changes a field's width and moves every column
after it while the style runs still name the original columns; a mask over
the grid cannot.

## 4. Emulator abstraction — why

The emulator is `vt100`, by Jesse Luehrs: small, pure, battle-tested by its
own suite. Until 0.11 it was a dependency. Since 0.12 its source is part of
termlens, as the private module `src/vt`, and **`vt100` in these documents
means that copy** unless they say "the crate". It is an implementation
detail:

- Public types (`Screen`, `Cell`, `Style`, `Color`, `MouseMode`) are
  termlens's own. vt100 types never appear in the API, so swapping the
  backend is a non-breaking change. The one piece of state vt100 does
  not track — the window title — termlens tracks itself in the sequence
  tracker, so it survives a backend swap too.
- The `Emulator` trait (`emu/mod.rs`) is deliberately the *narrowest*
  surface that the terminal loop needs: bytes in, a snapshot out, what is
  still open, the modes in force, a resize. So candidate backends
  (wezterm-term for wider escape coverage, alacritty_terminal for fidelity
  to a real terminal's quirks) can be evaluated behind a feature flag
  without touching layer 3+.
- Known vt100 limits: no reflow of scrollback on resize, and cluster
  handling for exotic emoji is whatever vt100 does (pinned by the
  unicode-torture snapshot rather than promised).
- vt100 has no character-set handling at all — `ESC ( 0` reaches
  `unhandled_escape` and is dropped — so **DEC Special Graphics is
  translated by termlens itself**. The sequence tracker holds the G0–G3
  designations, the `SI`/`SO` locking shift, and a pending SS2/SS3, and the
  emulator asks it, byte by byte and *before* stepping, whether the byte
  draws as a glyph; if so the glyph is staged in place of the byte and the
  staged stream is what the parser receives. The single shift is consumed
  when that character is processed, not when it is looked up, so a second
  reader (an open hyperlink label) still sees the same set. Scope is
  deliberately narrow and listed in `docs/LIMITATIONS.md`: G0–G3
  designation, locking shifts on G0/G1, SS2/SS3 for one character, two sets
  translated — DEC Special Graphics and the UK set — and everything else
  read as ASCII. `DECSC`/`DECRC` save and restore the charset state with the
  cursor, in one slot per screen as xterm keeps it (#685); `LS2`/`LS3` are
  not modelled. vt100 keeps the rendition half of a save in one slot for
  both grids, so the emulator keeps it per screen too, and sets the slot's
  rendition after vt100 restores (#819).
- vt100's tab stops are a hardcoded eight with no way to be told otherwise,
  so **the stop set is termlens's too**, and for the same reason: `HTS`,
  `TBC`, `CHT` and `CBT` reached `unhandled_escape`/`unhandled_csi` and were
  dropped, while `hts`, `tbc` and `cbt` sit in the terminfo entry every
  child is handed. The set is one flag per column in the sequence tracker;
  the *cursor column* each operation is relative to is the grid's, so the
  tracker classifies and the emulator resolves — feeding the bytes it still
  owes the parser first, so the position it reads is current rather than
  wherever the last feed stopped. A motion then goes out as `CSI n G`
  (`CHA`), which vt100 does dispatch, so this is a rewrite on the same
  staged stream the glyph substitution uses rather than a new grid
  operation. The original escape is fed rather than dropped: vt100 ignores
  all four, and dropping a final byte would leave its parser in a
  half-consumed escape that swallows the next one. Plain `HT` is rewritten
  too — vt100 *does* act on it, and its eight and a custom stop would
  disagree the moment an application set one; the `CHA` lands after it and
  wins, which is sound because `HT` draws nothing and only moves the cursor.
  Scope is in `docs/LIMITATIONS.md`: `TBC 0` and `TBC 3` only, back-tab to
  the nearest stop strictly left of the cursor, and a resize that extends
  into new columns with the default pattern while leaving existing stops
  alone.

### Why the source is copied

A patched copy was considered for the three attributes below, and rejected:
3,950 lines of someone else's code carried permanently, in a crate whose value
is being reviewable, to hold an 80-line patch. What changed is that a
dependency began to cost users something:

- **It kept termlens out of projects** (#987). The crate asks for
  `unicode-width` 0.2.2. `ratatui` 0.29 allows 0.2.0 only, and a lock file
  holds one 0.2.x, so `cargo add --dev termlens` failed in every project on
  that version of `ratatui`. termlens could not change what the crate asks
  for. CI now adds termlens to a project with `ratatui` 0.28, 0.29 and 0.30,
  and runs a test in each (`.github/scripts/check-beside-ratatui.sh`).
- **Every byte was read twice.** The crate drops the three attributes, and a
  published crate cannot patch one it depends on. So termlens had a second
  parser for them, which kept a second copy of every row as well.

What it costs: about 2,500 lines are termlens's to keep now, and a repair
upstream no longer arrives by itself. Three things keep that small:

- The folder's first commit is the crate's source, byte for byte, and
  `src/vt/README.md` lists what was changed since and how to see it.
- The crate stays a dev-dependency. Dependabot proposes each new version, and
  a test (`src/vt/upstream.rs`) feeds both the same bytes and compares all
  that they show, so a new version says by itself what it changed.
- What termlens never called was left out, so there is nothing to keep that
  nothing uses.

The licence is upstream's, MIT. Its notice is in the folder and in the
published crate, whose licence field names it.

### Blink, conceal and strikethrough

The crate keeps the colours of a cell and five attributes. Blink (`5`, `6`),
conceal (`8`), strikethrough (`9`) and what ends them reach no cell there.
That is not a missing nicety: **a test asserting that a password field is
masked passes against an application that prints the secret in clear**, because
the two renderings are identical in the grid and `with_styles()` cannot break
the tie either.

In the copy they are three more bits of `Attrs`, set and ended in `sgr` like
the others. Before, a second parser read the same bytes with every SGR
rewritten, and its bold, italic and underline stood for the three. A parameter
written with a sub-parameter (`9:1`) sets nothing: xterm reads sub-parameters
only on `38` and `48` (#688).

`sgr` hands a sequence to `unhandled_csi` when something in it was not carried
out, a colour cut short included. So `Screen::unsupported` needs no list of
what vt100 reads.

### Colours vt100 misreads

xterm reads an extended colour in several spellings, and vt100 in two of them.
`emu/colors.rs` therefore rewrites a plain SGR before the parser sees it, and
passes everything else on byte for byte: a sequence with a private prefix or an
intermediate byte, and one that is aborted. A form that is no colour goes with
its `38` or `48`, as xterm drops it (`48;9;4` is an underline, #956). The one
byte that moves is a control inside a sequence. vte carries out a C0 control
where it stands and goes on with the sequence, so the rewriter sends it on at
once, right behind the sequence's introducer, and goes on holding the rest,
which it still rewrites. A DEL or a byte from 0x80, which vte ignores there, is
left out (#755).

### What an edit leaves behind

Where vt100's fill is not xterm's, the emulator puts it right. An erase stores
the whole rendition in what it clears, where xterm's `ClearCells` keeps the
colours alone, so the emulator carries the erase out again in the colours
alone and sets the attributes in force back (#817). An erase, an insert, a
delete or a character drawn that splits a wide character leaves the half it
does not reach in that character's attributes, where xterm clears it in the
colours in force, so the emulator reads which character the edit splits and
erases it whole (#822, #891, #930). And what a scroll, `IL`, `DL`, `ICH`,
`DCH`, `SU` or `SD` brings in is default in vt100, where xterm fills it with
the colours in force (`bce`), so the emulator clears it again in those colours
(#818). A line feed is the one of these that is not a sequence, so the feed
splits at one only after an escape or while a colour is in force, which costs
a stream of plain text nothing.

## 5. Environment policy

Tests must be hermetic. `TERM=xterm-256color` is always set (unless the
test overrides it) so escape output matches what the emulator speaks
regardless of host. `env_clear()` blocks inheritance while keeping
`env()`-set variables — order-independent, unlike `std::process::Command`,
because a builder that silently drops your explicit `TERM` depending on
call order is a trap. `env_clear()` also pins `SHELL=/bin/sh` unless the
test sets `SHELL` itself: the PTY layer fills `SHELL` from the host's login
shell when it is absent, which put one machine-shaped value inside an
environment `env_clear` promises is hermetic (#221).

Without `env_clear` the child inherits the test process's environment, but
never `COLUMNS` or `LINES`: curses and `tput` take them over the size the
PTY reports, so a pair exported by the shell that ran the tests laid the
program out at that shell's size and kept it there across a resize (#709).
Set on the builder, either reaches the child like any other variable.

## 6. Input encoding

Mouse input is **mode-aware**: the emulator knows which tracking mode and
encoding the application enabled (`?9/?1000/?1002/?1003`; SGR `?1006`,
urxvt `?1015`, UTF-8 `?1005`, the last one set winning as in xterm),
`click`/`scroll` encode to match, and no tracking enabled is a typed
error — never bytes the application would misparse as keys. X10 (`?9`)
is xterm's too: a press carries the button alone, with no modifiers, and
a wheel notch is a typed error, since that mode reports neither. Modifiers ride
on the button code the same way for a button and a wheel notch (`+4` shift,
`+8` alt, `+16` ctrl), so `MouseButton::Left.ctrl()` and `Scroll::Up.ctrl()`
are one idiom; the wheel gets a chord type of its own (`ScrollChord`) so
that a wheel direction cannot be handed to `click_with`, since a notch has
no release and the two are different gestures on the wire. A button's
release carries the modifiers as its press does: SGR repeats the button
code with a final `m`, and the legacy, UTF-8 and urxvt forms send button
`3` plus the modifier bits, as xterm's `BtnCode` does (#701).

A **drag reports one motion per cell crossed**, interpolated on a straight
line and on both axes for a diagonal. A single report at the destination is
invisible to an application that only asks where a gesture started and where
it is now — which is why it went unnoticed — and wrong for every application
that acts *along* the path: a drawing surface painting each crossed cell, a
selection highlighting incrementally, a drag that must cross a pane edge to
register. A real pointer's exact path is not reproducible and does not need
to be; every intervening cell being reported is the property that matters.

**A gesture can also be driven a step at a time.** `mouse_down` presses
a button and holds it, `mouse_move` reports motion, and `mouse_up`
releases the button: a hover, and a drag whose middle a test can see. The
terminal keeps which buttons are held between the press and the release,
because whether a motion is reported at all depends on it: any-event
tracking (`?1003`) reports every motion, button-event tracking (`?1002`)
only while a button is down, and `?1000` and X10 none. A move the mode
cannot carry is a typed error, as a click without tracking is. A motion
carries the code of the button held, with the modifiers it was pressed
with, or `3` with none held, plus 32 — xterm's arithmetic — so a hover is
SGR `35` and a step of a left drag `32`, and a press, a move per cell and a
release send the bytes `drag` sends. With several buttons held, the code is
the lowest-numbered one's, left before middle before right, as xterm picks
it (`FirstBitN` over the buttons it holds, in `button.c`): reporting the
one pressed last turned a left drag into a right drag the moment the right
button went down as well. `drag` counts the buttons `mouse_down` holds in
the same way (#963).

**Focus events** (`ESC [ I` / `ESC [ O`) follow the same mode-aware contract
as the mouse: sent only when the application enabled mode 1004, refused with
a typed error when it did not. Without a way to deliver one, the unfocused
branch of a UI is not merely unasserted — it is unreachable, since no input
exists that can enter it.

`Key::encode` documents the xterm *default-mode* sequences (CSI arrows,
SS3 F1–F4, CSI-tilde function keys, DEL for Backspace). `send` is
mode-aware: cursor keys switch to their `ESC O _` application forms while
DECCKM is set, bracketed paste wraps only when mode 2004 is on, and mouse
reports match the tracking mode/encoding the application enabled — the
emulator knows every one of these modes, and the input path consults it,
so the bytes always match what the application configured its "terminal"
to send. The one thing no encoding can fix is the wire itself: `Esc`
immediately followed by another key is byte-identical to an Alt chord.
Where the `Esc` has a visible effect, waiting for it resolves the
ambiguity. Where it has none — leaving a text field's insert mode often
changes nothing — `send_after(delay, key)` puts the two writes in separate
reads instead. The delay is a named argument rather than a hidden constant,
and `send(Key::Esc)` carries no default separation: most suites send `Esc`
with nothing behind it, and a hidden sleep would slow all of them for a
hazard they do not have while making the tests that need it work for a
reason invisible at the call site. It is a heuristic either way — it works
by making the application's read boundary fall between two writes, and a
slow enough poll loop can still merge them.

A program that reads whole lines, a `[y/N]` prompt or a wizard, leaves
their editing to the terminal driver, which takes a byte for a character
unless the PTY has `IUTF8` set. Backspace after `é` then left the first of
its two bytes, and the program read a line that is not UTF-8, while the
screen looked right. So on Linux and macOS termlens sets the flag as it
opens the PTY, before the child can read it, as xterm does in UTF-8 mode
and kitty and tmux always do (#924); portable-pty does not. What termlens
types is always UTF-8, so nothing about it is optional. `stty -a` in the
child lists `iutf8`, and is otherwise what portable-pty gives.
