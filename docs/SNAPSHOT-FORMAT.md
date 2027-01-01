# The format of a saved screen

A saved screen is the picture of a terminal at one moment, in a file. It can be
a snapshot in your repository, a file that a failed test left behind, or the
output of `termlens inspect`. This page says what each line means. It also has
the rules for programs of your own that read such files, or write them.

**On this page:** [Two formats](#two-formats) ·
[The text format](#the-text-format) · [The JSON format](#the-json-format) ·
[What a reader accepts](#what-a-reader-accepts) ·
[Files of older versions](#files-of-older-versions) ·
[Why it is this way](#why-it-is-this-way)

## Two formats

| | Text | JSON |
| --- | --- | --- |
| Made for | people: it reads like the screen, and a change is easy to see in a pull request | programs: nothing is left out |
| Holds | the characters and the cursor, and the colours and styles if you ask for them | all that a `Screen` knows, also the title, the clipboard, the links and the history |
| Comes from | `assert_screen_snapshot!`, `screen.to_string()`, `screen.with_styles()`, `termlens inspect`, a failed test | `serde_json::to_string(&screen)` with the feature `serde`, `termlens render --json` |
| Read it back with | `Screen::parse(&text)` | `serde_json::from_str::<Screen>(&text)` |
| What you get | the same picture: `before.diff(&after)` is empty | the same screen: `before == after` |

`termlens diff` and `termlens render` read both.

Your saved files stay valid. Every version reads what the versions since 0.10.1
have written, and a test in this repository reads the files of each release.
[Stability](STABILITY.md#promised) has the promise in full.

## The text format

This is the task list of the [cookbook](COOKBOOK.md) in a small window, while a
new task is typed. The explanations on the right are not part of the file.

```text
size: 30x6  cursor: 5,15        ← the header: 30 columns, 6 rows, cursor in row 5, column 15
Tasks                   3 open  ← row 0
> Buy milk                      ← row 1
  Call Ada                      ← row 2
  Water the plants              ← row 3
                                ← row 4, which is empty
New task: Bread                 ← row 5, the last one
                                ← an empty line
styles:                         ← colours and styles, if you asked for them
0: 0-29 fg=6 bold               ← row 0, columns 0 to 29: text in colour 6, bold
1: 0-29 reverse                 ← row 1, columns 0 to 29: text and background swapped
```

### The rules

1. The first line is the header: `size: <columns>x<rows>`, two spaces and
   `cursor: <row>,<column>`.
2. Rows and columns count from 0. A place has the row first. Only the size has
   the columns first.
3. A cursor that the program has hidden is written as `cursor: hidden`.
4. Then comes the screen, one line for each row. An empty row is an empty line.
5. Blanks at the end of a row are left out.
6. A character that takes two columns, such as `東` and most emoji, stands there
   once. It counts as two columns.
7. Colours and styles come last, behind an empty line and the line `styles:`.
   Each row that has any gets one line: `<row>: <columns> <words>`. More than
   one piece of a row is separated by `; `, as in `2: 0-4 bold; 9 reverse`.
8. `<columns>` is the first and the last column of the piece. Both belong to it.
   One column alone is one number.
9. `<words>` are the words of the table below, in the order of the table.
10. What has neither a colour nor a style is not listed. If that is the whole
    screen, `(none)` stands under `styles:`.

| Word | The text is |
| --- | --- |
| `fg=6` | in this colour of the palette, a number from 0 to 255 |
| `fg=#1e1e2e` | in exactly this red, green and blue, two hexadecimal digits each |
| `bg=6`, `bg=#1e1e2e` | on a background of this colour |
| `bold` | bold |
| `dim` | fainter than usual |
| `italic` | slanted |
| `underline` | underlined |
| `blink` | blinking |
| `reverse` | with text and background swapped, often the selected row |
| `conceal` | hidden, often a password |
| `strikethrough` | crossed out |

The [cheat sheet](CHEATSHEET.md#colours-in-a-saved-screen) has the names of the
colours 0 to 15.

### What the text does not say

- **Anything that is not in the picture:** the title, the clipboard, links,
  images, the history, the bell and the modes of the terminal. Check them with
  the methods of `Screen`, or save the JSON.
- **Where a hidden cursor is.** Read back, it stands in row 0, column 0.
- **Which blanks there were at the end of a row.** A special blank, such as a
  no-break space, comes back there as an ordinary one.
- **Whether a long line goes on in the next row.**
- **That something was masked.** A
  [masked screen](../README.md#snapshots-that-survive-volatile-content) has the
  replacement in its place, and the columns, colours and styles of the original.

### What can stand around it

| Where | What | Who writes it |
| --- | --- | --- |
| above | lines from `---` to `---`, with `source:` and `expression:` | `insta`, in each `.snap` file |
| below | one line such as `--- exited: exit code 0 ---` | `termlens inspect` before 0.11 |

`termlens diff` and `termlens render` skip both. `Screen::parse` reads the
format and nothing else. So give it only what follows the second `---`.

## The JSON format

The same screen, shortened. Each `…` stands for what is left out here:

```text
{
  "format": 1,
  "cols": 30,
  "rows": 6,
  "cursor": { "row": 5, "col": 15, "visible": true },
  "cells": [
    [
      {
        "contents": "T",
        "style": { "fg": { "indexed": 6 }, "bg": "default", "bold": true, … },
        "wide": false,
        "wide_continuation": false
      },
      { "contents": "a", … },
      …
    ],
    …
  ],
  "state": { "title": "", … }
}
```

| Key | What it is |
| --- | --- |
| `format` | the number of this format, 1. A reader refuses a number that it does not know |
| `cols`, `rows` | the size, each from 1 to 1000 |
| `cursor` | its `row` and its `col`, and whether it is `visible`. A hidden cursor keeps its place here |
| `cells` | one list for each row, with one cell for each column |
| `state` | all that is not in the picture |

### A cell

| Key | What it is |
| --- | --- |
| `contents` | one character, with its accents. `""` where nothing was written, or where it was cleared |
| `style` | the colours `fg` and `bg`, then `bold`, `dim`, `italic`, `underline`, `blink`, `reverse`, `conceal` and `strikethrough`, each `true` or `false` |
| `wide` | `true` for a character that takes this column and the next one |
| `wide_continuation` | `true` for that next column. Its `contents` is `""` |

A colour is `"default"`, a number of the palette such as `{"indexed": 6}`, or
red, green and blue such as `{"rgb": [30, 30, 46]}`.

### The state

| Key | At first | What it is | Method of `Screen` |
| --- | --- | --- | --- |
| `title` | `""` | the title of the window | `title` |
| `alternate_screen` | `false` | whether the program draws on the second page, as full-screen programs do | `alternate_screen` |
| `bracketed_paste` | `false` | whether pasted text is marked as pasted | `bracketed_paste` |
| `application_cursor` | `false` | whether the arrow keys are sent in their second form | `application_cursor` |
| `mouse` | `"none"` | what the mouse reports: `"press"`, `"press_release"`, `"button_motion"` or `"any_motion"` | `mouse_mode` |
| `mouse_modes` | `0` | all that the program asked for, added up: 1, 2, 4 and 8 for the four above | `mouse_modes` |
| `clipboard` | `null` | what the program copied last: `targets` and `text` | `clipboard` |
| `bells` | `0` | how often the bell rang | `bells` |
| `focus_events` | `false` | whether the program is told when the window gets the focus | `focus_events` |
| `cursor_style` | `null` | the shape of the cursor and its blinking, a number from 0 to 8 | `cursor_shape`, `cursor_blink` |
| `links` | `[]` | the last links, 64 at most: `uri`, `id`, `label` and `closed` | `links` |
| `graphics` | `{"counts":{"kitty":0,"sixel":0,"deletes":0,"bytes":0},"payloads":[]}` | the images | `graphics` |
| `repaints` | `0` | how many pictures the program has drawn as a whole, marked with a begin and an end | `repaints` |
| `scrollback` | `[]` | the rows that left the screen at the top, as text, oldest first | `scrollback_text` |
| `scrollback_cells` | `null` | the same rows as cells, with `scrollback_styles(true)` | `scrollback_cell` |
| `wrapped` | `[false, …]` | for each row, whether its line goes on in the next row | `row_wrapped` |
| `insert_mode` | `false` | whether a character moves the rest of the row instead of replacing it | `insert_mode` |
| `line_wrap` | not there | only if it is `false`: what is too long for its row is cut off, and does not go on in the next row | `line_wrap` |
| `unsupported` | `[]` | the sequences that asked for something termlens does not have, 32 at most | `unsupported` |
| `unsupported_overflow` | `0` | how many more there were | `unsupported().overflow` |
| `visual_bells` | `0` | how often the program made the screen flash instead | `visual_bells` |

Each image in `payloads` of `graphics` has these keys:

| Key | What it is |
| --- | --- |
| `protocol` | `"kitty"` or `"sixel"` |
| `action` | `"transmit"`, `"place"`, `"transmit_and_place"`, `"delete"` or `"other"` |
| `format` | `"rgb"`, `"rgba"`, `"png"`, `"sixel"`, or `{"other": 7}` for a number that termlens does not know |
| `compressed` | whether the data is packed |
| `transmission` | how the data came: `"Direct"`, `"File"`, `"TempFile"` or `"SharedMemory"`, or `{"Other": 120}` for a letter that termlens does not know. `null` if the program did not say, and for sixel |
| `id` | the number that the program gave the image, or `null` |
| `size` | width and height in pixels, as the program stated them, or `null` |
| `cells` | columns and rows that it is to cover, or `null`. 0 is a side that the program left to the terminal |
| `chunks` | in how many pieces it came |
| `bytes` | how much data came |
| `at` | the row and the column of its upper left corner |
| `data` | the data as a list of bytes, or `null` if it was more than termlens keeps |
| `background_select` | only for sixel, and only if it is not 0: how the background is drawn |

## What a reader accepts

### Text

`Screen::parse` also reads what a person has written or changed by hand. Written
out again, such a file has the form above.

| Where | What is accepted too |
| --- | --- |
| ends of lines | those of Windows |
| the header | other blanks, or none, between its parts |
| the screen | fewer lines than rows, and lines shorter than the screen: the rest is blank |
| before `styles:` | more than one empty line, or none |
| `styles:` | rows in any order or more than once, empty lines, `(none)` beside others |
| a piece of a row | `4-4` for one column, words in any order or twice. Without any word, the piece has no style |
| numbers | `+5` and `007`, and colours in capital letters |

Where two pieces cover the same column, the later one replaces the earlier one.
So `0: 0-1 bold; 1 italic` makes column 1 italic and not bold.

Anything else is an `Error::Parse` with the number of the line: a word that is
not in the table, a row longer than the header says, a piece outside of the
screen, a control character, or text below the screen.

**The header says where the screen ends.** A program can have the word `styles:`
on its screen, so that word alone ends nothing. Leave the empty rows at the end
where they are. If you remove them from a file with colours, its list is taken
for a part of the screen.

### JSON

A reader of JSON is strict, because a wrong cell would be printed on your
terminal. These rules hold for every program that writes such a file:

| What is in the file | What termlens does |
| --- | --- |
| a key that it does not know, in a cell or a style | refuses the file, and names the key: the picture would not be complete |
| such a key in `state` or beside it | skips it |
| another number of rows or cells than the header says | refuses the file |
| a control character in a cell | refuses the file |
| more than one letter, digit or sign of ASCII in a cell | refuses the file |
| `wide` at an empty cell, or at one of these characters | refuses the file |
| `wide_continuation` at a cell with text, or not behind a `wide` one | refuses the file |
| a `wide` character without its second column | reads it, see below |
| more than 64 links or 32 unsupported sequences | refuses the file |
| a row of the history with more than 1000 cells, or more than 22,000 bytes of text | refuses the file |

A new version may add a key for a new attribute of a cell, and it writes that
key only where the attribute is set. So an older version, from 0.12 on, reads
every file that does not need it. It refuses the others instead of showing half
the picture. Any other change of the shape gets a new number in `format`.

A format without names, such as `postcard`, works as well, but only within one
version of termlens: it goes by the place of each field, and a new version may
add one in between. There, every field is written, also those that the JSON
leaves out.

## Files of older versions

| Written by | What is different | How it is read |
| --- | --- | --- |
| 0.10 | The JSON has no `format` | as format 1 |
| up to 0.11.1 | The cursor can stand behind the last column, where a full row leaves it | on the last column |
| up to 0.11.6 | An emoji such as `⚠️`, made of a sign and an invisible mark, took one column | as two columns, if the row has room for them |
| up to 0.11.6 | A wide character could lose its second column when the window got narrower | as it is, in the one column |

The third one matters for a text file with colours. Behind such an emoji, every
character moves one column to the right. The numbers under `styles:` and in the
header do not move with it, so they mean the character before. Nothing in the
text tells which version wrote it. The JSON has the columns, so keep that where
they matter.

The fourth one can do the same in a text file, where a row had other text behind
the cut character: termlens reads the character as a whole one if the row has
room for it.

## Why it is this way

- **Two formats:** the text is for reading, and everything else would be in the
  way there. But a tool must be able to save a screen without losing anything.
- **No title, clipboard or history in the text:** termlens learns to see more
  with time. If that appeared in the text, each new thing would change every
  snapshot that exists.
- **No blanks at the end:** nobody sees them, and many editors remove them.
- **Colours below the screen and not in it:** the screen stays readable. A
  selected row that moves is a change of two lines.
- **Columns as the terminal counts them:** a place in the file is the same place
  that `cell` and `find` use, also behind wide characters.
- **The file says how large the screen is:** a tool can refuse a damaged file at
  once, and needs no more memory than that screen takes.
