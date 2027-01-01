# When a test fails

<!-- A copy of docs/WHEN-A-TEST-FAILS.md, made by tools/skill.sh: change it there. -->

A wait that fails names its line in your test, and shows the screen that was
there instead:

```text
Error: timed out after 5s: the condition of `wait_until` never became true (tests/tasks.rs:9)
--- screen at timeout ---
size: 50x8  cursor: hidden
Tasks                                       3 open
┌────────────────────────────────────────────────┐
│  Buy milk                                      │
│> Call Ada (done)                               │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit

styles:
0: 0-49 fg=6 bold
3: 1-48 fg=2 reverse
```

Read it in this order:

1. **The first line** says what happened, and in which line of your test. The
   tables below say what it means.
2. **The screen** shows what was there. Here the test waited for `2 open`, and
   the program still shows `3 open`.
3. **The list of styles** says what is not plain text. Here row 3 has swapped
   colours, so `Call Ada` is the selected entry. [More on
   it](#how-to-read-a-saved-screen) is below.
4. **A note** at the end of the first line, where there is one, names the most
   likely reason.

On GitHub you find all of it in the log of the step that failed.

**Is the line in a function of your own,** which several tests call? Write
`#[track_caller]` above that function. Then the message names the line that
called it.

On this page:
[what the first line means](#what-the-first-line-means) ·
[how to read a saved screen](#how-to-read-a-saved-screen) ·
[a test that fails now and then](#a-test-that-fails-now-and-then) ·
[which failures leave a file](#which-failures-leave-a-file)

## What the first line means

`…` stands for a part that is left out here.

### The time ran out

| You see | What happened | What to do |
| --- | --- | --- |
| ``timed out after 5s: the condition of `wait_until` never became true`` | What the test waited for did not come. | Compare your text with the screen, letter by letter. Is it cut off at the edge, or does it go on in the next row? `logical_text()` joins such rows. Was there a click before it? `find` gives the row first, and `click` takes the column first. |
| ``timed out after 5s while waiting for `myapp` to exit`` | `wait_exit` waited for the program to end, and it goes on. | Look at the screen. Has the key that ends it arrived, and does the program ask anything before it ends? |
| `… — note: 12 rows have scrolled off the top …` | The text may have been there, and has moved out of the window. | Look for it with `full_text()`. That has the rows above the window too. |
| `… — note: the application queried the terminal (^[[?u) and received no answer …` | The program asked the terminal something, and may be waiting for the answer. | See [the questions that termlens leaves unanswered](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md#questions-that-stay-unanswered). |
| ``… — note: the last thing the application wrote was `^[[?4m`, which termlens does not carry out …`` | This may be a question that termlens does not know. Often it is a harmless setting. | Look at the condition first. If the program does stand still there, it needs a way on without an answer. |
| `… — note: the application left 3 bytes of input unread` | Your key has not been read. The program is busy with something else, or waits for something else. | Find out what keeps it busy. A longer timeout helps only if it does come back. |
| `… — the program has drawn nothing since it was started` | The program has not begun to draw. | Does it wait for input before it draws anything? Then send that first. |
| `timed out after … while waiting for the screen to hold still for 100ms` | The text came, but the screen never stood still. A spinner or a fast clock moves on it. | Use `wait_until`, and hide what moves: [the recipe](cookbook.md#8-a-screen-with-a-clock-or-a-spinner). |
| `… — no output has been read since the resize …` | The program did not draw after the resize. Mostly it was not listening yet. | Press a key and wait for its effect, and resize then: [the recipe](cookbook.md#6-another-size-of-the-window). |
| `… but the application never emitted a DEC 2026 synchronized update …` | `wait_frame` needs a program that marks where each of its pictures begins and ends. Most do not. | Use `wait_until` or `snapshot_after`. |

### The program had ended

| You see | What happened | What to do |
| --- | --- | --- |
| ``terminal closed (EOF) before the condition of `wait_until` became true — the program has ended: exit code 1`` | The program ended before the text came. | The last screen often says why, for example with a panic message. Did an earlier key quit the program? |
| `… — the program has ended: killed by signal: Segmentation fault` | It crashed. On Windows this is an exit code such as `0xc0000005`. | Look for the crash in the program, not in the test. |
| ``failed to send Char('x') to `myapp`: the program has ended: exit code 7`` | The test pressed a key after the program had ended. | Was it meant to end there? Then write `wait_exit()` and not another key. |

### A key or a click did not arrive

| You see | What happened | What to do |
| --- | --- | --- |
| `input not receivable: the application has not enabled mouse tracking …` | The click came before the program had asked for the mouse, or it never asks. On Windows Server 2022 it can be Windows' own console, which does not say so for a program with crossterm. | Wait for it first: `t.wait_until(\|s\| s.mouse_mode() != MouseMode::None)?` |
| `input not receivable: mouse at (50, 2) is outside the 40x5 grid …` | Mostly, column and row are the wrong way round. | The mouse takes the column first: `click(col, row)`. |
| ``failed to send literal text to `myapp`: the application is not reading its input …`` | The program stopped reading, and the terminal holds no more of your input. | Wait for what the program shows when it is ready for input, and send then. |

### The program did not start

| You see | What happened | What to do |
| --- | --- | --- |
| ``failed to spawn `myapp`: there is no program `myapp` on PATH …`` | It is not installed on this machine, or its name has a typing mistake. | For a program of your own package, use `termlens::bin!("myapp")`. Install any other before the tests, in CI too. |
| `failed to spawn …: cannot execute …: No such file or directory …` | There is no such file. A test runs in the folder of its package. | For a program of your own package, use `termlens::bin!("myapp")`. |
| ``failed to spawn `git status`: …`` | The name holds the arguments too. | They are separate: `.arg("status").spawn("git")` |
| ``failed to spawn `python3`: `python3` is a bare program name and env_clear() removed PATH …`` | Without `PATH`, nothing finds a program by its name alone. | Leave `env_clear()` out, or give the full path. |

### The screen is not the saved one

| You see | What happened | What to do |
| --- | --- | --- |
| `snapshot assertion for '…' failed …` | There is no saved screen yet, or it looks different now. | `cargo insta review` shows both and asks which is right. If the program is wrong, repair it and keep the saved one. |

`cargo insta review` needs a terminal to ask in. Elsewhere, look at the files
that end in `.snap.new`, and `cargo insta accept` takes all of them.

### Rarer messages of a wait

| You see | What happened | What to do |
| --- | --- | --- |
| `… while waiting for 100ms of output silence` | `wait_idle` ends once the program writes nothing for that long. This one went on writing. | Use `wait_until`. Where the program draws the same picture again and again, `wait_stable` is enough. |
| ``… while waiting for a row matching `^Total: [0-9]+$` `` | No row on the screen fits the pattern of `wait_until_matches`. | Compare it with the screen. The pattern has to fit in one row. |
| `… while waiting for a complete frame matching the predicate (3 complete frames observed)` | The program drew whole pictures, and your condition was true for none of them. | Compare your text with the screen, letter by letter. |
| `… — the application has not completed a repaint since the frame this terminal last returned …` | `wait_frame` waits for the next picture, and none came. | Is the text there already? Then use `wait_until`. |
| `… — the application is inside an unfinished DEC 2026 synchronized update …` | The program stopped in the middle of a picture. | Find out what it waits for there. |
| `… — the application began a DEC 2026 synchronized update and has not ended it …` | The same, where `wait_frame` waited for the picture. | The same. |
| `… — the DEC 2026 synchronized update the application began before the resize to 60x10 has not ended …` | The resize came in the middle of a picture, and the program never finished it. | Wait for a whole picture with `wait_frame`, and resize then. |
| `… — output has been read since the resize, but none of it drew anything …` | The program answered the resize, and not with a picture. | Press a key and wait for its effect, and resize then. |
| `… inside an unfinished escape sequence …` | The output stops in the middle of a command to the terminal, such as a title without its end. | Look for what the program writes last. |
| `… — note: the application is not reading its input (1 terminal reply could not be delivered)` | The program asked the terminal something, and does not read the answer. | Find out what keeps it busy. |
| `… — the program has ended: exit code 3, and something it started still has the terminal open` | The program is over, but a helper that it started goes on. So the wait could not know that nothing more comes. | Find out why the program ended, and let it stop its helpers. |
| `… — the program has ended: exit code 3, and not all of its output is on the screen yet` | The program is over, and termlens was still at work on what it wrote last. That takes longest on a large screen in a debug build. | Give the wait more time. |
| `… — the program closed its terminal and is still running` | It went on in the background, as a server does. Nothing more comes on this screen. | If it ends by itself, `wait_exit()` waits for that. |
| ``i/o error: `myapp` exited and something else in this process reaped it, so its exit status is lost …`` | Other code in your test took the exit code first, for example with `waitpid(-1, …)`. Or your test ignores `SIGCHLD`, and then the system throws it away. | Leave the end of the program to termlens. |
| `… — note: the Windows console has sent nothing yet …` | On Windows a console stands between your program and termlens. It had not started when the wait ran out, and so your program had not either. | Give the wait more time. On a busy machine a console can need two seconds to start, or more. |
| `… — note: the Windows console has sent nothing at all …` | On Windows a console stands between your program and termlens. This one did not start, and so your program did not either. | Run the test again. It happens when many tests start at once, so fewer at a time help: `cargo test -- --test-threads=2` |

### Rarer messages about input

| You see | What happened | What to do |
| --- | --- | --- |
| ``failed to send literal text to `myapp`: the application is reading its input more slowly than the deadline allows …`` | It does read, but not so much in so little time. The rest still arrives, so do not send it again. | Give the terminal a longer `timeout`, or send less at once. |
| `…; this write of 200000 bytes had not finished …` | The program ended while it still had text to read. | Look at the last screen: why did it end? |
| `failed to send …: the bytes were not acknowledged within …` | The machine was so busy that termlens itself did not get to write. The input still arrives, so do not send it again. | Give the terminal a longer `timeout`, or run fewer tests at once. |
| `input not receivable: the application enabled button-event mouse tracking …` | The program hears of a moving mouse only while a button is held. | Use `mouse_down` and then `mouse_move`, or `drag`. |
| `input not receivable: the application enabled press-and-release mouse tracking …` | The program does not ask how the mouse moves. | Use `click` or `drag`. |
| `input not receivable: the application enabled X10 mouse tracking …` | The program asked for presses alone. No terminal tells it of a wheel, a movement or a release then. | Use `click`. |
| `input not receivable: mouse at (250, 2) is unrepresentable in the legacy mouse encoding …` | The program uses the oldest form of a mouse report, which ends at column and row 222. | Click further to the left. No terminal can say it in this form. |
| `input not receivable: the application has not enabled focus reporting …` | The program did not ask to hear when its window is selected. | Wait for that first: `t.wait_until(\|s\| s.focus_events())?` |
| ``input not receivable: cannot deliver Term to `myapp`: the program has ended: exit code 0`` | The signal came after the program had ended. | Wait for something it shows while it runs, and send the signal then. |
| ``i/o error: cannot deliver Term to `myapp`: Operation not permitted …`` | The program runs as another user, for example through `sudo`. | Send the key that ends it. |
| `input not receivable: nothing to record …` | `Recorder::stop` has no picture, because the program does not mark where one begins and ends. | Use `snapshot_after` for each picture that matters. |
| `input not receivable: assert_screen_snapshot!(screen, after = …) …` | `after` waits for a picture, and a `Screen` is one that is there already. | Give it the terminal: `assert_screen_snapshot!(t, after = …)` |

### Rarer messages about the start

| You see | What happened | What to do |
| --- | --- | --- |
| `failed to spawn …: cannot execute …: it is a directory` | The path names a folder. | Add the name of the program in it. |
| `failed to spawn …: cannot execute …: its #! interpreter "/bin/zsh" does not exist` | The first line of the script names a program that is not there. | Install it, or correct the line. A name that ends in `\r` means Windows line ends: save the script with those of Linux. |
| `failed to spawn …: cannot execute …: Exec format error …` | The file is no program for this machine. It is empty, or it was built for another processor. | Build it again, for this machine. |
| `failed to spawn …: … is not executable …` | The file may not be run. | `chmod +x` on the file. |
| `failed to spawn …: cannot execute …: Windows cannot start this kind of file` | It is a script, and Windows does not read its `#!` line. Or it is no program at all. | Start the program that reads the script: `.arg("tool.py").spawn("python")` |
| `failed to spawn …: current_dir(…) is not an existing directory` | There is no such folder. | A path without `/` in front starts in the folder of the package. |
| `failed to spawn …: no program name given …` | The name is empty, often because a variable in your test is. | Look at what the test gives to `spawn`. |
| ``failed to spawn …: there is no PATH to look for `myapp` in …`` | The test itself was started without the variable `PATH`. | Give the full path of the program, or set a `PATH` with `.env("PATH", …)`. |
| `invalid terminal size: …` | A size below 2 or above 1,000. | Columns come first: `size(80, 24)`. |
| `PTY error: …` | The system gave no terminal, mostly because too many are open. | Run fewer tests at once: `cargo test -- --test-threads=4` |

### Other messages

| You see | What happened | What to do |
| --- | --- | --- |
| `could not parse a saved screen: line 2: …` | What was given to `Screen::parse` or to the `termlens` command is not a saved screen. | Copy it again, from `size:` to the last line. |
| `the terminal emulator failed and the screen stopped advancing: …` | This is a fault of termlens, and not of your program. | Please [report it](https://github.com/vyncint/termlens/issues), with the message. |

## How to read a saved screen

```text
size: 50x8  cursor: hidden                           ← 50 columns, 8 rows, and no cursor to be seen
Tasks                                       3 open   ← row 0: rows and columns count from 0
┌────────────────────────────────────────────────┐
│  Buy milk                                      │
│> Call Ada                                      │   ← row 3
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit

styles:                                              ← what is not plain text
0: 0-49 fg=6 bold                                    ← row 0, columns 0 to 49: colour 6 and bold
3: 1-48 reverse                                      ← row 3, columns 1 to 48: swapped colours
```

Swapped colours are usually the selected entry. `fg` is the colour of the text
and `bg` the one behind it. The
[cheat sheet](cheatsheet.md#colours-in-a-saved-screen) says which number is
which colour, and [The format of a saved screen](https://github.com/vyncint/termlens/blob/main/docs/SNAPSHOT-FORMAT.md) has all
the rules. A message leaves the list out if it has more than 500 parts, as for a
picture in many colours. The line above the screen says so then, and
[the file](#which-failures-leave-a-file) has the list.

To see such a screen in colour, copy it from `size:` on into a file:

```sh
cargo install termlens-cli --locked
termlens render --ansi screen.txt              # here in the terminal
termlens render --svg --out screen.svg screen.txt
termlens diff saved.txt now.txt                # what differs between two
```

## A test that fails now and then

It looks at a moment when the program was not ready. A longer timeout hides
that and does not remove it. Look for one of these:

1. **The picture from before the key.** The test waited for something that was
   already there, so the wait was over at once. Wait for what only the key
   brings.
2. **Half a picture.** The test waited for something that is not drawn last.
   Wait for the last thing, mostly the line at the bottom. Or use
   `snapshot_after`, which also waits until the screen stands still.
3. **A wait, and then an `assert!` on `t.screen()`.** These are two moments.
   Use the screen that the wait returns, or put both into one wait.
4. **A resize right after the start.** The program may not be listening yet.
   Press a key and wait for its effect first.
5. **Something outside the test:** a port or a folder that two tests use at
   the same time, or the time of day.
6. **The console that ships with Windows.** There a key can wait until the next
   one is typed, if it arrives just as the program begins to read text.
   Microsoft's newer console does not do that, and
   [the limits](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md#windows) say how to get it.
7. **A program that prints something and ends at once.** macOS can throw away
   what it printed, though it rarely does. Let a shell hold it until you have
   looked, as with `sh -c 'myapp list; read line'`, and press Enter then.

To make it happen more often, run it again and again beside others:

```sh
for i in $(seq 50); do cargo test --test tasks -- --test-threads=16 || break; done
```

## Which failures leave a file

In CI you want to see the screen, and not only read about it. Set
`TERMLENS_ARTIFACT_DIR` to a folder, and the
[report action](https://github.com/vyncint/termlens/blob/v0.11.16/.github/actions/report/README.md) shows what was written
there:

| | Prints the screen | Leaves a file |
| --- | --- | --- |
| a wait that fails, or a key that cannot be sent | yes | yes, in `TERMLENS_ARTIFACT_DIR` |
| a screen that is not the saved one | yes, as a comparison | yes, the `.snap.new` beside the saved one. In CI only with `INSTA_UPDATE=new` |
| a plain `assert!` | only if you ask for it: `assert!(…, "{screen}")` | no |

Each of these files has the last screen. To see how the program got there, record
the run: [`record`](https://docs.rs/termlens/latest/termlens/struct.Terminal.html#method.record)
has an example for a test that fails. It needs a program that
[marks its frames](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md#waiting).
