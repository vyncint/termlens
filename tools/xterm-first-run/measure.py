#!/usr/bin/env python3
"""First run on a CI runner: what does xterm answer under Xvfb, and how fast?

Temporary. It decides how the comparison is built and goes away with it.

`measure.py run` starts xterm; `measure.py inside KIND OUT` is what xterm runs.
"""

import fcntl
import json
import os
import random
import select
import shutil
import subprocess
import sys
import termios
import time
import tty

ESC = "\x1b"
CSI = ESC + "["
ST = ESC + "\\"


class Term:
    """The program's own terminal, in raw mode."""

    def __init__(self):
        self.fd = os.open("/dev/tty", os.O_RDWR)
        self.saved = termios.tcgetattr(self.fd)
        tty.setraw(self.fd)
        fcntl.fcntl(self.fd, fcntl.F_SETFL, os.O_NONBLOCK)
        self.extra = b""

    def talk(self, out, replies=1, timeout=10.0, end=None):
        """Write `out`, then read until `CSI 0 n` has come `replies` times."""
        data = out.encode() if isinstance(out, str) else out
        data += b"\x1b[5n" * replies
        got = b""
        until = time.monotonic() + timeout
        want = b"\x1b[0n"
        while got.count(want) < replies:
            left = until - time.monotonic()
            if left <= 0:
                return got + b"<TIMEOUT>"
            r, w, _ = select.select([self.fd], [self.fd] if data else [], [], left)
            if r:
                try:
                    got += os.read(self.fd, 65536)
                except BlockingIOError:
                    pass
            if w and data:
                try:
                    n = os.write(self.fd, data[:4096])
                    data = data[n:]
                except BlockingIOError:
                    pass
        return got.replace(want, b"")


def show(b):
    return "".join(chr(c) if 32 <= c < 127 else ("\\e" if c == 27 else "\\x%02x" % c) for c in b)


def sums(got):
    """The four hex digits of each DECRQCRA reply."""
    out = []
    for part in got.split(b"\x1bP")[1:]:
        body = part.split(b"\x1b\\")[0]
        out.append(body.split(b"!~")[1].decode() if b"!~" in body else "?" + show(body))
    return out


def sgrs(got):
    return [p.decode() for p in got.replace(b"\x1b[", b"").split(b"m")[:-1]]


def cells(rows, cols):
    return [(r, c) for r in range(1, rows + 1) for c in range(1, cols + 1)]


def q_sum(r, c):
    return f"{CSI}1;1;{r};{c};{r};{c}*y"


def q_sgr(r, c):
    return f"{CSI}{r};{c};{r};{c}#|"


def facts(t, out):
    def ask(name, text):
        out.write(f"{name}: {show(t.talk(text))}\n")

    t.talk(ESC + "c")
    ask("size", CSI + "18t")
    ask("DA1", CSI + "c")
    ask("DA2", CSI + ">c")
    ask("DA3", CSI + "=c")
    ask("XTVERSION", CSI + ">q")
    ask("CPR", CSI + "6n")
    ask("DECXCPR", CSI + "?6n")
    ask("cursor report", CSI + "1$w")
    ask("tab stops", CSI + "2$w")
    for what in ["r", "s", "m", " q", '"p', '"q', "t", "$|", "*|"]:
        ask(f"DECRQSS {what!r}", ESC + "P$q" + what + ST)
    ask("title set and asked", ESC + "]2;a title" + ST + CSI + "21t")
    ask("wrap pending", ESC + "c" + "x" * 200 + CSI + "H" + "x" * 20 + CSI + "1$w")

    t.talk(ESC + "c")
    for prefix, modes in [("?", list(range(0, 120)) + list(range(1000, 1070)) + list(range(2000, 2050)) + [8452]), ("", range(0, 40))]:
        got = t.talk("".join(f"{CSI}{prefix}{m}$p" for m in modes))
        reply = {}
        for part in got.split(b"$y"):
            if b";" in part:
                m, v = part.replace(b"\x1b[", b"").replace(b"?", b"").split(b";")
                reply[int(m)] = int(v)
        out.write(f"DECRQM {prefix or 'ansi'}: " + " ".join(f"{m}={v}" for m, v in reply.items() if v) + "\n")

    # Known cells: what each setting of the sum says about them.
    line = (
        "A" + "\u00e9" + "e\u0301" + "\u6771" + "\U0001f600" + "\u26a0\ufe0f" + " " + CSI + "1mB" + CSI + "0;4mU"
        + CSI + "0;7mR" + CSI + "0;5mK" + CSI + "0;8mH" + CSI + "0m"
        + ESC + "(0" + "qx" + ESC + "(B" + "\u2500" + CSI + "5C" + "\xa0"
    )
    t.talk(ESC + "c" + line)
    for flags in [0, 1, 3, 7, 11, 15, 17, 19, 23, 31]:
        got = t.talk(f"{CSI}{flags}#y" + "".join(q_sum(1, c) for c in range(1, 21)))
        out.write(f"sums with XTCHECKSUM {flags}: " + " ".join(sums(got)) + "\n")
    got = t.talk(f"{CSI}23#y" + CSI + "2;3r" + CSI + "?6h" + q_sum(1, 1) + CSI + "?6l" + q_sum(1, 1))
    out.write("sum of row 1 with and without origin mode, rows 2-3: " + " ".join(sums(got)) + "\n")

    colours = [
        "", "1", "2", "3", "4", "4:3", "5", "7", "8", "9", "21", "53", "1;2", "31", "91", "38;5;3", "38;5;11",
        "38;5;200", "38;2;1;2;3", "38:2::1:2:3", "48;5;200", "48;2;250;251;252", "41;92;1;3;9", "58;5;3",
    ]
    for i, c in enumerate(colours):
        got = t.talk(f"{ESC}c{CSI}{c}mX{q_sgr(1, 1)}{q_sgr(1, 2)}{CSI}K{q_sgr(1, 2)}{CSI}2J{q_sgr(2, 1)}")
        out.write(f"SGR {c!r}: X is {sgrs(got)[:1]}, the next cell {sgrs(got)[1:2]}, erased {sgrs(got)[2:]}\n")

    # Printing: the text, the wraps and the history in one go.
    t.talk(ESC + "c" + "".join(f"line {i}\r\n" for i in range(30)) + "w" * 95 + "\r\n" + line)
    for name, seq in [("screen", CSI + "i"), ("all pages", CSI + "?11i")]:
        try:
            os.truncate("/tmp/printed", 0)
        except OSError:
            pass
        start = time.monotonic()
        t.talk(seq)
        for _ in range(200):
            if os.path.exists("/tmp/printed") and b"\f" in open("/tmp/printed", "rb").read():
                break
            time.sleep(0.005)
        took = time.monotonic() - start
        data = open("/tmp/printed", "rb").read() if os.path.exists("/tmp/printed") else b"(no file)"
        out.write(f"printed {name} in {took * 1000:.1f} ms: {data!r}\n")
    t.talk(ESC + "c" + CSI + "31;1mred" + CSI + "0m plain")
    t.talk(CSI + "10i" + CSI + "11i")
    time.sleep(0.5)
    out.write("dumps: " + " ".join(f"{f}={os.path.getsize(f)}" for f in os.listdir(".") if f.endswith((".xhtml", ".svg", ".html"))) + "\n")


def timing(t, out, rows, cols):
    t.talk(ESC + "c" + CSI + "23#y" + "".join("the quick brown fox "[i % 20] for i in range(rows * cols - 1)))
    every = cells(rows, cols)

    def clock(name, f, n=5):
        best = []
        for _ in range(n):
            start = time.perf_counter()
            f()
            best.append((time.perf_counter() - start) * 1000)
        out.write(f"{cols}x{rows} {name}: " + " ".join(f"{b:.1f}" for b in best) + " ms\n")

    clock("an empty exchange", lambda: t.talk(""), 20)
    clock("a full reset", lambda: t.talk(ESC + "c" + CSI + "23#y"), 10)
    clock("the sum of every cell, one write", lambda: t.talk("".join(q_sum(r, c) for r, c in every)))
    clock("the colours of every cell, one write", lambda: t.talk("".join(q_sgr(r, c) for r, c in every)))
    clock("both, one write", lambda: t.talk("".join(q_sum(r, c) + q_sgr(r, c) for r, c in every)))
    clock("both, 100 cells at a time", lambda: [t.talk("".join(q_sum(r, c) + q_sgr(r, c) for r, c in every[i:i + 100])) for i in range(0, len(every), 100)])
    clock("the sum, one cell at a time", lambda: [t.talk(q_sum(r, c)) for r, c in every], 2)


PIECES = [
    "a", "bc", "\u6771", "\u4eac", "e\u0301", "\r", "\n", "\b", "\t", "x" * 7, "hello world ", CSI + "H", CSI + "3;5H",
    CSI + "2;4r", CSI + "r", CSI + "?6h", CSI + "?6l", CSI + "J", CSI + "1J", CSI + "2J", CSI + "K", CSI + "1K",
    CSI + "2K", CSI + "L", CSI + "M", CSI + "P", CSI + "@", CSI + "X", CSI + "S", CSI + "T", ESC + "M", ESC + "D",
    ESC + "E", ESC + "7", ESC + "8", CSI + "41m", CSI + "1m", CSI + "38;5;99m", CSI + "0m", CSI + "7m", CSI + "4h",
    CSI + "4l", CSI + "?1049h", CSI + "?1049l", CSI + "A", CSI + "B", CSI + "3C", CSI + "2D", CSI + "9G", CSI + "4d",
]


def steady(t, out, rows, cols, streams, seed):
    """The same streams twice, in another order: every answer has to be the same."""
    rng = random.Random(seed)
    work = ["".join(rng.choice(PIECES) for _ in range(rng.randint(5, 40))) for _ in range(streams)]
    asks = "".join(q_sum(r, c) + q_sgr(r, c) for r, c in cells(rows, cols))
    clean = ESC + "\\" + CSI + "?47h" + ESC + "[m" + CSI + "r" + CSI + "H" + ESC + "7" + CSI + "2J" + CSI + "?47l" + ESC + "c" + CSI + "23#y"

    def one(s):
        return t.talk(clean + s + CSI + "6n" + CSI + "1$w" + CSI + "?6l" + CSI + "r" + asks)

    start = time.perf_counter()
    first = [one(s) for s in work]
    took = time.perf_counter() - start
    order = list(range(streams))
    rng.shuffle(order)
    second = {i: one(work[i]) for i in order}
    differ = [i for i in range(streams) if first[i] != second[i]]
    out.write(f"{cols}x{rows}: {streams} streams in {took:.2f} s, {took * 1000 / streams:.2f} ms each; {len(differ)} answered differently the second time\n")
    timeouts = sum(b"<TIMEOUT>" in a for a in first)
    out.write(f"{cols}x{rows}: {timeouts} timeouts\n")
    for i in differ[:5]:
        out.write(f"  {show(work[i].encode())}\n    {show(first[i])[:300]}\n    {show(second[i])[:300]}\n")


def inside(kind, path):
    t = Term()
    with open(path, "w", buffering=1) as out:
        try:
            size = os.get_terminal_size(t.fd)
            if kind == "facts":
                facts(t, out)
            elif kind == "timing":
                timing(t, out, size.lines, size.columns)
            elif kind.startswith("steady"):
                steady(t, out, size.lines, size.columns, int(kind.split(":")[1]), int(kind.split(":")[2]))
            out.write("done\n")
        except BaseException as e:  # the reader of the log has nothing else
            import traceback
            out.write("FAILED " + traceback.format_exc())
            raise


def xterm(geometry, kind, path):
    options = {
        "allowWindowOps": "true",
        "bellOnReset": "false",
        "printerCommand": "cat >> /tmp/printed",
        "printerNewLine": "false",
        "printerFormFeed": "true",
        "printAttributes": "0",
        "saveLines": "200",
        "scrollBar": "false",
    }
    args = ["xterm", "-geometry", geometry]
    for k, v in options.items():
        args += ["-xrm", f"XTerm.VT100.{k}: {v}"]
    args += ["-e", sys.executable, os.path.abspath(__file__), "inside", kind, path]
    return subprocess.Popen(args, stdin=subprocess.DEVNULL)


def finish(p, path, timeout):
    start = time.monotonic()
    try:
        code = p.wait(timeout)
    except subprocess.TimeoutExpired:
        p.kill()
        code = "killed after the timeout"
    text = open(path).read() if os.path.exists(path) else "(nothing written)\n"
    print(text, end="")
    print(f"-- xterm ended: {code}, {time.monotonic() - start:.1f} s", flush=True)


def run():
    work = "/tmp/measure"
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    os.chdir(work)
    print("== start and stop, 30 times, 20x6")
    times = []
    for i in range(30):
        path = f"{work}/start{i}"
        start = time.monotonic()
        p = xterm("20x6", "nothing", path)
        try:
            p.wait(20)
        except subprocess.TimeoutExpired:
            p.kill()
            print(f"start {i}: no end in 20 s")
        times.append((time.monotonic() - start) * 1000)
        if not (os.path.exists(path) and "done" in open(path).read()):
            print(f"start {i}: nothing came back")
    print("ms: " + " ".join(f"{t:.0f}" for t in times), flush=True)
    for geometry in ["80x24", "20x6"]:
        print(f"== facts {geometry}", flush=True)
        finish(xterm(geometry, "facts", f"{work}/facts-{geometry}"), f"{work}/facts-{geometry}", 120)
        print(f"== timing {geometry}", flush=True)
        finish(xterm(geometry, "timing", f"{work}/timing-{geometry}"), f"{work}/timing-{geometry}", 300)
    for geometry, n in [("80x24", 200), ("20x6", 3000), ("12x5", 3000)]:
        print(f"== steady {geometry}", flush=True)
        finish(xterm(geometry, f"steady:{n}:1", f"{work}/steady-{geometry}"), f"{work}/steady-{geometry}", 600)
    print("== four xterms side by side, 20x6", flush=True)
    start = time.monotonic()
    many = [(xterm("20x6", f"steady:2000:{i}", f"{work}/par{i}"), f"{work}/par{i}") for i in range(4)]
    for p, path in many:
        finish(p, path, 600)
    print(f"all four: {time.monotonic() - start:.1f} s")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run()
    else:
        inside(sys.argv[2], sys.argv[3])
