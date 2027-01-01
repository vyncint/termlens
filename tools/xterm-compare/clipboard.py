"""Temporary. Streams that set and read the clipboard from several xterms at once, with the tool as it was before
(`before`), with the new end of the answers alone (`answers`), and as it is now (`now`)."""
import subprocess
import sys

part = sys.argv[1]
if part != "now":
    before = "d7721fd5f42b905a8a48fdfcbcf79b86f09fb9e6"
    subprocess.run(["git", "fetch", "-q", "--depth=1", "origin", before], check=True)
    files = ["xterm.rs"] if part == "answers" else ["xterm.rs", "relay.rs", "ask.rs"]
    files = [f"tools/xterm-compare/src/{file}" for file in files]
    subprocess.run(["git", "checkout", "-q", before, "--", *files], check=True)
path = "tools/xterm-compare/src/table.rs"
text = open(path, encoding="utf-8").read()
start = "pub(crate) fn tables() -> Vec<Collected> {\n    let mut out = Vec::new();\n"
assert text.count(start) == 1
text = text.replace(start, start + """    for n in 0..900 {
        let text: &[u8] = match n % 3 {
            0 => b"\\x1b]52;c;aGVsbG8=\\x07a",
            _ => b"\\x1b]52;c;?\\x07b",
        };
        out.push(Collected {
            from: "the clipboard".to_owned(),
            stream: Stream::cut(text),
            size: Size { cols: 80, rows: 24 },
        });
    }
""")
open(path, "w", encoding="utf-8").write(text)
