# Security policy

**In short:** Found a weakness? Report it privately, as the next section says, and not in
an issue. termlens is a tool for tests: it runs the programs that you name, with your
rights, and it has no sandbox.

On this page:
[Report a vulnerability](#report-a-vulnerability) ·
[What termlens promises, and what not](#what-termlens-promises-and-what-not) ·
[What a program can make termlens keep](#what-a-program-can-make-termlens-keep) ·
[What the project does](#what-the-project-does)

## Report a vulnerability

**Please do not open a public issue for it.**

1. Use the button "Report a vulnerability" under the Security tab of the repository. This is
   GitHub's
   [private vulnerability reporting](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability).
2. If that does not work for you, write to the maintainer at <vyncint@icloud.com>, with the
   subject `[SECURITY] termlens`.

| You can expect | |
|---|---|
| an answer | within 72 hours |
| a repair | within 90 days, and we aim to be much faster. We ask you to publish nothing before it, or before the 90 days are over |
| your name in the advisory and in the changelog | unless you don't want that |
| money | no. There is no bug bounty |

Only the latest release gets repairs. Before 1.0 they come as a new 0.x release.

## What termlens promises, and what not

**The program under test has your rights.** termlens starts it as a shell would. So run only
programs that you would run anyway, or run the tests in a container.

**What the program prints must not harm your test process.** It is read, and never executed.
If a program's output can corrupt memory, make the test process crash, or make it use memory
without a limit, that is a vulnerability, and we want to hear of it.

**A failed test shows what was on the screen,** in its message and in the files of
`TERMLENS_ARTIFACT_DIR`. So a real password on the screen gets into the log.
[Limitations](docs/LIMITATIONS.md#what-a-failed-test-can-disclose) says what to do.

## What a program can make termlens keep

Everything that a program's output can fill has a limit. At worst, a hostile program wastes
the time of its own test, and every wait ends at its deadline.

| What the program writes | What is kept |
|---|---|
| lines that scroll away | the newest 1000, or what `scrollback` says |
| frames | the newest 8, and the times of the newest 512 |
| questions | 1 MiB of answers that it has not read. What comes after is thrown away, counted, and named in the next error |
| a title, a link or a clipboard text, `OSC …` | 64 KiB each. A longer title is cut, and a longer clipboard text or link is refused. `unsupported()` lists them |
| links | the newest 64, with 4 KiB of text each |
| a sequence that does not end | 256 bytes of a colour, 128 bytes of the head of a picture, and 256 KiB of the control data of a kitty picture, where kitty gives up as well |
| pictures | the newest 512, and 4 MiB of their data, or what `capture_graphics` says |
| sequences nobody knows | 32 different ones. The rest is counted |
| a recording | 2 million cells, or what `record_budget` says. The oldest frames go first |

The `termlens` command refuses a text screen of more than 1 GiB. For JSON it has no limit.

**Answers have a limit in bytes, and not in their number.** With a limit in number, a program
that asked a fair number of questions at once did not get all its answers. And the reader
never waits for room, so a hostile program cannot block the test process either.

**Decoding a picture** has limits of its own, because there a few bytes can ask for a lot of
memory: a picture of `65535x65535` takes twenty bytes to announce. Nothing above 4096x4096 is
decoded, sixel colours end at 65,536, and compressed data is unpacked only as far as the
announced size needs. It happens only when a test calls `GraphicsPayload::decode`, which needs
the feature `decode`.

## What the project does

CI checks each of these on every change.

**`unsafe` is confined to 22 audited blocks.** Everything that reads the output
of a program is safe Rust. Each block calls the system's library, has a comment that says why
that is sound, and carries its own `#[allow(unsafe_code)]`. None of them touches memory that
the program can reach. Five are for Windows, and the others for Unix.

| Calls | What for |
|---|---|
| **To start the program** (`src/spawn.rs`) | |
| `sigaction` | Does the system fetch the status of ended programs by itself? |
| `access` | finding the program, as the PTY library finds it |
| `dlsym` | looking up two functions that an old glibc does not have |
| `posix_spawn` and its settings | starting it, where glibc is 2.34 or newer. No code of the test process runs in the new one (#1003) |
| `waitpid` | waiting for a program that was started like that |
| `sigaction`, `setsid`, `ioctl`, `execve` and a few more, after a `fork` | starting it everywhere else. Nothing there takes memory or a lock |
| `close_range` | closing the other files of the test process in it, on Linux |
| `opendir`, `readdir`, `fcntl` | the same, where the system has no such call |
| **To open the first terminal on Windows** (`src/library_folders.rs`) | |
| `GetDllDirectoryW` | Has the process named another folder for libraries than the current one? |
| `SetDllDirectoryW` | Until the console is found, none come from the current folder |
| **To start it on Windows** (`src/ctrl_c.rs`, `src/no_box.rs`) | |
| `SetConsoleCtrlHandler` | The program hears Ctrl+C, also where the test process ignores it (#1083) |
| `RtlGetCurrentPeb` | Does the test process ignore it? Then it does so again afterwards |
| `SetThreadErrorMode` | If Windows cannot run it, that is an error, and no box that waits for a click |
| **To ask or to end a terminal** (`src/terminal.rs`) | |
| `BorrowedFd::borrow_raw` | a second descriptor of the PTY for the reader, and one for the writer |
| `tcgetattr`, `tcsetattr` | line editing by whole characters, on Linux and macOS (#924) |
| `ioctl` with `FIONREAD` | How much input did the program leave unread? (#790) |
| `waitid` with `WNOWAIT` | Has the program ended? Its status stays where it is (#630) |
| `kill` | `Terminal::signal`, and the end of a test. It is used only while the number belongs to the program (#714, #774) |
| `getsid`, `getpgid` | Which processes belong to this terminal? On Linux (#1009) |
| `fcntl` | The end of a test must not wait for a full PTY |
| `tcflush` | throwing away input that nobody read, for the same reason (#628) |
| **In the command** (`termlens-cli`) | |
| `pthread_sigmask` | A signal must not end `render --out` in the middle of a file (#927) |

A new block needs that `#[allow]`, or clippy refuses it. And
`.github/scripts/check-unsafe-blocks.sh` compares the number above with the source, where any
other kind of `unsafe` code is refused (#864).

**Dependencies.** `cargo-deny` refuses a crate with a known vulnerability, a withdrawn version,
a licence that is not on the list, and a source other than crates.io. Dependabot proposes
updates every week.

**Workflows.** Every GitHub Action is pinned to a full commit. The token is read-only, and a job
that needs more asks for it by itself. Nothing from outside gets into a script as text.
`zizmor` checks that, and `.github/zizmor.yml` has the accepted findings with their reasons.

**Releases.** Only an administrator can set a `v*` tag. A release runs all of CI again and
publishes through crates.io's Trusted Publishing, with a token that lives for minutes. No
token is stored.

**Commits.** Each one is signed off by a person, and CI refuses those of bots, except for
Dependabot's ([CONTRIBUTING.md](CONTRIBUTING.md#6-ai-tooling-policy) §6).
