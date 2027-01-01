#!/usr/bin/env python3
"""Temporary, for the branch alone: breaks one rule of the emulator at a time,
and says whether the comparison with xterm notices.

mistakes.py check           each mistake applies, and the library compiles
mistakes.py run PART PARTS  builds and runs the comparison for each
"""
import re
import subprocess
import sys
import time

VT = "crates/termlens/src/vt/"
EMU = "crates/termlens/src/emu/"

# The rule, the file, what is there, what is put there instead.
MISTAKES = [
    ("margins: RI and SD scroll the region alone", VT + "grid.rs",
     """        let between =
            &mut self.rows[usize::from(self.scroll_top)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let num_removed = usize::from(count).min(num_between);
        between.rotate_right(num_removed);""",
     """        let between =
            &mut self.rows[..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let num_removed = usize::from(count).min(num_between);
        between.rotate_right(num_removed);"""),
    ("margins: IL pushes rows out at the bottom margin", VT + "grid.rs",
     """        if count == 0 {
            return;
        }
        if !(self.scroll_top..=self.scroll_bottom).contains(&self.pos.row) {
            return;
        }
        let between = &mut self.rows[usize::from(self.pos.row)..=usize::from(self.scroll_bottom)];""",
     """        if count == 0 {
            return;
        }
        if !(self.scroll_top..=self.scroll_bottom).contains(&self.pos.row) {
            return;
        }
        let between = &mut self.rows[usize::from(self.pos.row)..];"""),
    ("margins: CUU from below the region stops at its top", EMU + "vt100.rs",
     "let min = if row < top { 0 } else { top };",
     "let min = if row < top || row > bottom { 0 } else { top };"),
    ("origin mode: CUP stays above the bottom margin", VT + "grid.rs",
     "self.row_clamp_bottom(self.origin_mode);",
     "self.row_clamp_bottom(false);"),
    ("origin mode: a cursor report counts from the top margin", EMU + "seq.rs",
     """        if frame.origin {
            frame.top
        } else {
            0
        }""",
     "        frame.top * 0"),
    ("origin mode: DECRC restores it", EMU + "seq.rs",
     "frame.origin = frame.saved_origin;",
     "frame.origin = false;"),
    ("wraps: a row that goes on in the next is marked", VT + "grid.rs",
     ".wrap(wrap && prev_pos.row + 1 == new_pos.row);",
     ".wrap(wrap && prev_pos.row + 1 == new_pos.row && scrolled == 0);"),
    ("wraps: a character past the bottom margin scrolls", VT + "grid.rs",
     "let scrolled = self.row_inc_scroll(1, on_row);",
     "let scrolled = { let _ = on_row; self.row_inc_clamp(1); 0 };"),
    ("wide characters: drawing over one half clears the other", VT + "screen.rs",
     "next_cell.set(' ', attrs);",
     "next_cell.set('?', attrs);"),
    ("wide characters: one that does not fit goes to the next row", VT + "grid.rs",
     "if self.pos.col <= self.size.cols() - width {",
     "if self.pos.col <= self.size.cols() - width.min(1) {"),
    ("marks: an accent joins the letter before it", VT + "screen.rs",
     """                .unwrap()
                .append(c);""",
     """                .unwrap()
                .append(' ');"""),
    ("tabs: CBT goes to the nearest stop on the left", EMU + "seq.rs",
     "match (0..at).rev().find(|&c| self.stops[usize::from(c)]) {",
     "match (0..at.saturating_sub(1)).rev().find(|&c| self.stops[usize::from(c)]) {"),
    ("tabs: RIS puts the stops back", EMU + "seq.rs",
     "                    self.tabs.reset();\n",
     ""),
    ("insert mode: DECSTR ends it", EMU + "seq.rs",
     """        self.cursor_style = None;
        self.insert_mode = false;
        let frame""",
     """        self.cursor_style = None;
        let frame"""),
    ("erases: ED fills with the colour in force", VT + "grid.rs",
     """        for row in self.drawing_rows_mut().skip(usize::from(pos.row) + 1) {
            row.clear(attrs);""",
     """        for row in self.drawing_rows_mut().skip(usize::from(pos.row) + 1) {
            let _ = attrs;
            row.reset();"""),
    ("erases: EL 1 takes the cursor's own cell too", VT + "grid.rs",
     "for col in 0..=pos.col.min(size.cols() - 1) {",
     "for col in 0..pos.col.min(size.cols() - 1) {"),
    ("edits: DCH stops at the end of the row", VT + "grid.rs",
     "row.remove(pos.col..pos.col.saturating_add(count).min(size.cols()));",
     "row.remove(pos.col..pos.col.saturating_add(count.min(5)).min(size.cols()));"),
    ("scrolls: SD fills with the colour in force", EMU + "vt100.rs",
     "            b'T' => self.fill_rows(top, top + count.min(region) - 1),\n",
     "            b'T' => {}\n"),
    ("scrolls: rows of a region that begins at the top are kept", VT + "grid.rs",
     "let scrollback_enabled = self.scroll_top == 0;",
     "let scrollback_enabled = self.scroll_top == 0 && self.scroll_bottom + 1 == self.size.rows();"),
    ("resets: RIS puts the cursor's shape back", EMU + "seq.rs",
     """                    self.cursor_style = None;
                    self.reset_charsets();""",
     "                    self.reset_charsets();"),
    ("resets: DECSTR ends the margins", EMU + "seq.rs",
     """        let frame = self.frame_mut();
        *frame = ScreenFrame::default();""",
     """        let frame = self.frame_mut();
        let (top, bottom) = (frame.top, frame.bottom);
        *frame = ScreenFrame::default();
        (frame.top, frame.bottom) = (top, bottom);"""),
    ("alternate screen: ?1049h clears it", VT + "screen.rs",
     "                    self.screen.alternate_grid.clear();\n",
     ""),
    ("alternate screen: ?1049l puts the cursor back", VT + "screen.rs",
     """                    screen.exit_alternate_grid();
                    self.decrc();""",
     "                    screen.exit_alternate_grid();"),
    ("attributes: SGR 22 ends dim", VT + "attrs.rs",
     """    pub fn set_normal_intensity(&mut self) {
        self.mode &= !TEXT_MODE_INTENSITY;""",
     """    pub fn set_normal_intensity(&mut self) {
        self.mode &= !TEXT_MODE_BOLD;"""),
    ("colours: SGR 100 to 107 are the bright ones", VT + "screen.rs",
     "screen.attrs.bgcolor = super::Color::Idx(to_u8!(*n) - 92);",
     "screen.attrs.bgcolor = super::Color::Idx(to_u8!(*n) - 100);"),
    ("colours: SGR 38;2 takes red, green and blue in this order", VT + "screen.rs",
     "screen.attrs.fgcolor = super::Color::Rgb(r, g, b);",
     "screen.attrs.fgcolor = super::Color::Rgb(b, g, r);"),
    ("character sets: DECRC restores the one in use", EMU + "seq.rs",
     "                self.shifted_out = saved.shifted_out;\n",
     "                let _ = saved.shifted_out;\n"),
    ("character sets: one glyph of the line drawing set", EMU + "seq.rs",
     "b'v' => \"\\u{2534}\", // ┴",
     "b'v' => \"\\u{2533}\", // ┳"),
    ("titles: OSC 0 sets the title", EMU + "seq.rs",
     """                        .strip_prefix(b"0;")
                        .or_else(|| content.strip_prefix(b"2;"))""",
     """                        .strip_prefix(b"2;")"""),
    ("repeats: REP draws as many as it says", EMU + "vt100.rs",
     "self.draw_repeated(glyph, count);",
     "self.draw_repeated(glyph, count.min(3));"),
    # These are next to something that the list of known differences has.
    ("wide characters: ICH clears one that it cuts in two", EMU + "vt100.rs",
     "                if splits || pending || pushed.is_some() {",
     "                if pending || pushed.is_some() {"),
    ("wide characters: DCH clears one that it cuts in two", EMU + "vt100.rs",
     "let leaves = wide_continuation(end);",
     "let leaves = false && wide_continuation(end);"),
    # Two places clear the other half, and without one of them nothing changes.
    ("wide characters: ECH clears both halves", [
        (VT + "row.rs",
         """        self.clear_wide(i);
        self.cells[usize::from(i)].clear(attrs);""",
         "        self.cells[usize::from(i)].clear(attrs);"),
        (EMU + "vt100.rs", "if split != [None; 2] {", "if false && split != [None; 2] {"),
    ], None, None),
    ("wide characters: ECH takes no character that it does not reach", EMU + "vt100.rs",
     "(b'X', count) => (at, at + count.clamp(1, cols - at) - 1),",
     "(b'X', count) => (at, at + count.clamp(1, cols - at)),"),
    ("scrolls: a line feed fills with the colour in force", EMU + "vt100.rs",
     """            Motion::LineFeed if scrolls => {
                let bottom = self.tracker.bottom_margin();
                self.fill_rows(bottom, bottom);
            }""",
     "            Motion::LineFeed if scrolls => {}"),
    ("wraps: CUB at a pending wrap counts from the last column", EMU + "vt100.rs",
     "self.move_to(row, at.saturating_sub(n));",
     "self.move_to(row, col.saturating_sub(n));"),
    ("insert mode: a character pushes the row right", EMU + "vt100.rs",
     "if drawn && self.tracker.insert_mode() {",
     "if drawn && self.tracker.insert_mode() && i == 0 {"),
    ("saved cursor: ESC 8 brings a pending wrap back", VT + "grid.rs",
     "        self.pos = self.saved_pos;\n",
     "        self.pos = self.saved_pos;\n        self.col_clamp();\n"),
    ("margins: DECSTBM puts the cursor in the corner", VT + "grid.rs",
     """        self.pos.row = self.scroll_top;
        self.pos.col = 0;
    }""",
     "    }"),
    ("marks: a second accent stays on its letter", VT + "cell.rs",
     "if len >= CONTENT_BYTES - 4 {",
     "if len >= 3 {"),
    ("attributes: SGR 24 ends an underline", VT + "screen.rs",
     "[24] => screen.attrs.set_underline(false),",
     "[24] => {}"),
]


def text_of(path):
    with open(path, encoding="utf-8") as file:
        return file.read()


def write(path, text):
    with open(path, "w", encoding="utf-8") as file:
        file.write(text)


def with_mistake(path, old, new, run):
    edits = [(path, old, new)] if isinstance(path, str) else path
    before = {file: text_of(file) for file, _, _ in edits}
    try:
        for file, old, new in edits:
            text = text_of(file)
            if text.count(old) != 1:
                return f"found {text.count(old)} times"
            write(file, text.replace(old, new))
        return run()
    finally:
        for file, text in before.items():
            write(file, text)


def check():
    bad = 0
    for rule, path, old, new in MISTAKES:
        def compiles():
            done = subprocess.run(
                ["cargo", "check", "--quiet", "--locked", "-p", "termlens", "--no-default-features"],
                capture_output=True, text=True)
            return "" if done.returncode == 0 else done.stderr
        says = with_mistake(path, old, new, compiles)
        print(f"{'ok ' if not says else 'BAD'} {rule}")
        if says:
            bad += 1
            print(says[:1500])
    print(f"{len(MISTAKES)} mistakes, {bad} that do not work")
    return bad


def run(part, parts):
    # A mistake counts as noticed only if nothing is found without it: in run
    # 16 a difference that was there anyway stood for half of them.
    chosen = [("none: nothing is planted", MISTAKES[0][1], None, None), *MISTAKES[part::parts]]
    missed = 0
    for rule, path, old, new in chosen:
        def compared():
            built = subprocess.run(
                ["cargo", "build", "--quiet", "--locked", "--release", "-p", "xterm-compare"],
                capture_output=True, text=True)
            if built.returncode:
                return None, 0.0, built.stderr
            began = time.time()
            done = subprocess.run(
                ["tools/xterm-compare/run.sh", "--at-most", "1"],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            return done.returncode, time.time() - began, done.stdout
        if old is None:
            status, took, said = compared()
            print(f"without a mistake: exit {status} after {took:5.1f} s", flush=True)
            if status != 0:
                print(said[-3000:], flush=True)
                print("so what follows would prove nothing")
                return 1
            continue
        status, took, said = with_mistake(path, old, new, compared)
        red = status == 1 and ("A NEW DIFFERENCE" in said or "no longer true" in said)
        missed += not red
        first = re.search(r"A NEW DIFFERENCE, from (.*)\n(.*)\n", said)
        stream = re.search(r"printf '(.*)'\n", said)
        gone = len(re.findall(r"is no longer true", said))
        print(f"{'RED   ' if red else 'MISSED'} exit {status} after {took:5.1f} s: {rule}", flush=True)
        if first and stream:
            print(f"         {first[1]}\n         '{stream[1]}'\n         {first[2].strip()}", flush=True)
            if "EL 1 takes" in rule:
                # For the README, which shows what such a message looks like.
                print(said[said.index("A NEW DIFFERENCE"):], flush=True)
        else:
            print(said[-3000:], flush=True)
        if status not in (0, 1):
            print(said[-1500:], flush=True)
        if gone:
            print(f"         {gone} entries of the list no longer true", flush=True)
    print(f"{missed} not noticed")
    return missed


if __name__ == "__main__":
    if sys.argv[1:] == ["check"]:
        sys.exit(1 if check() else 0)
    sys.exit(1 if run(int(sys.argv[2]), int(sys.argv[3])) else 0)
