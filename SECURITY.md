# Security Policy

`termlens` is a development-time test harness. It spawns the programs *you*
tell it to spawn, in a PTY, with the environment you configure — it is not
intended to process untrusted input in production. That said, bugs that allow
a spawned program's output to corrupt the harness process (e.g. memory safety
issues in escape-sequence handling) are treated as security issues.

## Posture

What the project does continuously, enforced by required CI on every change:

- **`unsafe` is confined to seventeen audited blocks, all Unix-only.** Each
  one calls the C library, sits under its own `SAFETY` comment and carries
  its own `#[allow(unsafe_code)]`. None touches memory the child can
  influence.

  Eight start the child (`src/spawn.rs`):
  1. `sigaction(2)` asks whether the kernel reaps this process's children.
  2. `access(2)` resolves the program the way the PTY layer does.
  3. `dlsym(3)` looks up two functions of glibc that are newer than the
     glibc Rust itself asks for. Their types are the two
     `unsafe extern "C" fn` in the source: a type runs nothing, and the
     calls are in the next block.
  4. `posix_spawn(3)`, with the calls that say what to do before the exec,
     starts the child where glibc is 2.34 or newer. No code of this process
     runs in that child (#1003).
  5. `waitpid(2)` waits for a child started like that.
  6. The `pre_exec` hook runs in a forked child, everywhere else. It repeats
     portable-pty's own hook step by step and ends in `execve(2)`. It takes
     no memory from Rust's allocator, whose lock another thread may have held
     at the `fork`. Descriptors are marked close-on-exec rather than closed,
     so that a failed exec can be reported (#563), and the umask step is left
     out because termlens never sets a umask.
  7. `close_range(2)` marks those descriptors on Linux, and
  8. `opendir(3)`, `readdir(3)` and `fcntl(2)` do it where the kernel has no
     such call.

  Eight ask or end a terminal (`src/terminal.rs`):
  1. `BorrowedFd::borrow_raw` borrows the PTY master's descriptor, which std
     then duplicates, close-on-exec, for the reader and the writer thread.
  2. `tcgetattr(3)` and `tcsetattr(3)`, on Linux and macOS, add `IUTF8` to a
     new PTY's settings, so that a line prompt is edited by characters
     (#924).
  3. `ioctl(2)` with `FIONREAD` asks how many bytes of input the application
     left unread, through a descriptor of the slave opened for that one call,
     so a wait's timeout can say so (#790); it writes one `int`.
  4. `waitid(2)` with `WNOWAIT` asks whether a child has exited, or has
     already been reaped (#630), without reaping it.
  5. `kill(2)` sits behind `Terminal::signal` and `Drop`'s teardown, which
     signals the child, the process group it leads (#714) and, on Linux, the
     other groups of its session (#835). It does so only while their numbers
     cannot be another program's: while the child is unreaped, or after that
     while something that the terminal left behind still holds its number
     (#774).
  6. `getsid(2)` and `getpgid(2)` tell `Drop` on Linux which session and
     group a process is in, for the numbers that `kill(2)` takes. So it finds
     the terminal's own processes and no others (#1009).
  7. `fcntl(2)` sets the master descriptor non-blocking, and
  8. `tcflush(2)` flushes unread slave input, so that the teardown cannot be
     held up (#628).

  One is in the `termlens` command: `pthread_sigmask(2)` holds back the
  signals that would end `render --out` in the middle of a write (#927).

  The workspace sets `unsafe_code = "warn"` and CI runs clippy with
  `-D warnings`, so a new block fails unless it carries that `#[allow]` as
  well: the attribute is what review has to see, not a count the lint
  keeps. The count above is held to the code by
  `.github/scripts/check-unsafe-blocks.sh`, which looks at every `unsafe`
  keyword in `crates/*/src` outside comments and string literals. Each one
  that opens a block counts once, two on a line count twice, and the type of
  a C function does not count. Any other (`unsafe impl`, `unsafe fn`,
  `unsafe trait`, an `unsafe extern` block) fails it, since there is none
  (#864). Everything on the parsing path is pure Rust: escape
  sequences from the child are parsed, never executed or evaluated.
- **Dependency policy** (`cargo-deny` job): RUSTSEC advisories, yanked
  crates, license allowlist, and crates.io-only sources — on every PR, with
  weekly grouped Dependabot updates and Dependabot alerts enabled.
- **The emulator is a copy, and termlens watches the original.** The library
  carries the source of the crate `vt100` 0.18.1 in `crates/termlens/src/vt`,
  so `cargo audit` in your project does not report an advisory about that
  crate. termlens keeps the crate as a dependency of its tests for this
  reason: an advisory turns the `cargo-deny` job red, and Dependabot proposes
  each new version, which a test then compares with the copy.
- **Workflow security** (`zizmor` job at `--persona=pedantic`): every
  GitHub Action is pinned to a full commit SHA, checkouts don't persist
  credentials, the workflow token is read-only by default with write scopes
  granted per job, and inputs reach shell steps only via environment
  variables. Accepted findings are documented in `.github/zizmor.yml`.
- **Release integrity**: `v*` tags are ruleset-protected (admin-only),
  releases re-run the full CI gates, and publishing prefers crates.io
  Trusted Publishing (short-lived OIDC tokens) over stored secrets.
- **Provenance**: every commit requires a DCO sign-off, and CI rejects
  bot-authored commits except Dependabot's, which is exempt from the
  identity rule only: its messages are checked like any other
  (CONTRIBUTING.md, AI tooling policy).

Resource-exhaustion notes for the paranoid: every buffer a child's output
can reach is bounded, and a hostile child can at worst waste its own test's
time budget. The reader uses a fixed 8 KiB buffer; every wait is
deadline-bounded; retained scrollback is capped at the configured length
(1000 rows by default, `scrollback(0)` to disable) and stored as text, with
cells kept too when `scrollback_styles(true)` is set. At most 8 completed
frames and 512 frame timings are retained. A captured `OSC 52` payload is
dropped past 64 KiB; an OSC string is kept to its first 64 KiB, and the
rest of its body never reaches the emulator, which
otherwise holds an unterminated one whole; the rewriter of colours holds at
most 256 bytes of a CSI while it waits for the final byte; **undelivered
query replies are capped at 1 MiB** and discarded past it, counted and named
in the next wait's error; the capture of a DCS-class header is fixed at 128
bytes, and a kitty control block is kept to its first 256 KiB, the length at
which kitty itself gives up on an escape that is still arriving; `OSC 8`
hyperlinks are held to the most recent 64 spans with a 4 KiB label each; and
the set of distinct unanswered queries kept for diagnostics is capped, with
the remainder counted.

A recording drops its oldest frames to stay within `record_budget`
(default 2 million cells). The terminal keeps the newest picture data
within `capture_graphics` (default 4 MiB), up to 512 pictures. The same
byte budget applies across a recording's frames, counting shared images
once. The command-line tool refuses text screens larger than 1 GiB.
JSON input has no such size limit.

**Decoding** is the one place where a child's bytes choose an allocation
rather than merely filling one, so it has a ceiling of its own: no image is
decoded above 4096x4096, sixel colour registers stop at 65536, and a
compressed kitty payload is inflated only as far as its declared size needs.
Without those, sizes the payload picks — kitty's `s=`/`v=`, sixel's raster
attributes, its `!n` repeat count, its `#n` register index — set the
allocation directly: `!4294967295~` is twelve bytes and a declared
`65535x65535` about twenty, and either asks for tens of gigabytes. This was
true of every release before 0.7.0; `GraphicsPayload::decode` sits behind the
off-by-default `decode` feature and is only reached when a test calls it, so
a suite that merely counts images was never exposed.

The reply cap is a byte bound rather than a queue depth on purpose: a depth
bounds the wrong thing. Two earlier versions counted queue slots and both
shorted a well-behaved application asking a legitimate batch of startup
probes, while a byte bound leaves the queue itself unbounded — so the drain
can never block on it, which is what keeps a hostile child from deadlocking
the harness rather than merely slowing its own test.

## Supported versions

| Version        | Supported          |
| -------------- | ------------------ |
| latest 0.x     | :white_check_mark: |
| older releases | :x:                |

Only the most recent release receives fixes. Pre-1.0, fixes ship as a new 0.x
release rather than backports.

## Reporting a vulnerability

**Please do not open a public issue for suspected vulnerabilities.**

- Preferred: use GitHub
  [Private Vulnerability Reporting](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability)
  — the "Report a vulnerability" button under the Security tab.
- Interim / fallback: email the maintainer at <vyncint@icloud.com> with the
  subject line `[SECURITY] termlens`.

You should receive an acknowledgement within 72 hours.

## Disclosure

We follow **90-day coordinated disclosure**: we ask that you give us up to 90
days from your report to publish a fix before any public disclosure. In
practice we aim to be much faster. We will credit reporters in the advisory
and CHANGELOG unless you prefer otherwise.

There is **no bug bounty** for this project.
