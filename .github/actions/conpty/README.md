# termlens conpty action

On Windows a console stands between a program and its terminal. The one that
ships with Windows does not pass on what the program writes: it draws the
output on a screen of its own, and sends its drawing. A
[termlens](https://crates.io/crates/termlens) test there sees text, colours
and the cursor, but no finished frames, no pictures, and none of the questions
that the program asks its terminal.

Microsoft also publishes a newer console that sends the output as the program
wrote it. This action puts it on PATH, and termlens uses it from then on.

## What you get

| A test on Windows can check | with Windows' own console | with the newer one |
|---|:-:|:-:|
| text, colours, cursor, resizing, typed keys, the exit | ✔ | ✔ |
| bracketed paste, cursor shape, clipboard writes, the bell | ✔ | ✔ |
| finished frames: `wait_frame`, `frame_timings`, `record` | — | ✔ |
| pictures: sixel and kitty graphics | — | ✔ |
| the mouse | ✔, but not on Windows Server 2022 | ✔ |
| whether the program asked for the focus, or switched line wrap off | — | ✔ |
| what the program asks the terminal, and the answers it gets | — | ✔ |
| sequences termlens does not know: `unsupported()` | — | ✔ |

## The one line

Put it before the step that runs the tests:

```yaml
- uses: vyncint/termlens/.github/actions/conpty@v0.12.0
```

On Linux and macOS the step does nothing and says so. It can stay in a matrix
without an `if:`.

## A complete small workflow

This is a whole file, for example `.github/workflows/test.yml`:

```yaml
name: test
on:
  pull_request:

permissions:
  contents: read

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-latest, macos-latest, windows-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v7
      - uses: vyncint/termlens/.github/actions/conpty@v0.12.0
      - run: cargo test
```

## The same on your own machine

In PowerShell, once:

```powershell
$version = '1.25.261218001'
curl.exe --fail --location --output conpty.zip "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/$version"
(Get-FileHash conpty.zip).Hash   # 86E2D70F26646B6D717471D31D3C66651DE9C2D96FD3E893A798E1682C9054ED
Expand-Archive conpty.zip
mkdir console-host
copy conpty/runtimes/win-x64/native/conpty.dll console-host
copy conpty/build/native/runtimes/x64/OpenConsole.exe console-host
```

Then put that folder on PATH in the window where you run the tests:

```powershell
$env:PATH = "$PWD\console-host;$env:PATH"
cargo test
```

On a PC with an ARM processor, take `win-arm64` and `arm64` in place of
`win-x64` and `x64`. The two files have to come from the same package.

## Questions people ask first

| Question | Answer |
|---|---|
| Do I need it? | Only for what the table above lists for the newer console alone. Without it termlens works as before |
| Does it change my Windows? | No. Two files go into a folder, and only programs that find that folder on PATH can use them |
| Which Windows does it run on? | Windows 10 version 1809 or later and Windows Server 2019 or later, on x64 and arm64 |
| Who makes it, and under which licence? | Microsoft, from the source of Windows Terminal, under the MIT licence |
| What about a PC without it? | Tests that need it fail there. Follow the section above once on that PC |
| What does "the Windows console has sent nothing at all" mean? | The console never started, and so neither did the program. That is a [known fault](../../../docs/LIMITATIONS.md#windows) on a very busy machine. Run the test again |
| Does termlens download anything by itself? | No. Neither the crate nor the command contains the files or fetches them |
| How do I know it is the right file? | The action holds the package's SHA-256 and stops if the download differs |
| Will my snapshots differ? | A screen's text and colours should not. What can differ is what Windows' own console swallows or switches on itself, such as the focus events in a screen saved as JSON |

## Details

The action fetches one package,
[Microsoft.Windows.Console.ConPTY](https://www.nuget.org/packages/Microsoft.Windows.Console.ConPTY),
from nuget.org, and takes two files out of it: `conpty.dll` and
`OpenConsole.exe`, of one version and for the runner's processor. The folder
with the two is on PATH for the steps that follow, in the same job. Each job
has a machine of its own, so put the step into every job with such tests.

Inputs, both optional:

- `version`: another version of the package. The default is the one this
  action was tested with.
- `sha256`: the SHA-256 of that version's package. The action takes no
  version without it, and no hash without a version.
