# The source of `vt100`, carried inside termlens

[`vt100`](https://crates.io/crates/vt100/0.18.1) is the crate that reads what a
terminal program writes and keeps the screen it draws. Jesse Luehrs wrote it.

This folder holds the eleven files of the `src/` folder of its version 0.18.1.
Its licence, MIT, is in
[`LICENSE`](https://github.com/vyncint/termlens/blob/main/crates/termlens/src/vt/LICENSE).
The folder's first commit holds them as crates.io serves them, not one byte
changed.

Nothing uses these files yet: termlens is still built with the crate. The next
commits take them into use.
[Issue 987](https://github.com/vyncint/termlens/issues/987) says why termlens
carries a copy.

## What was changed

- The files are formatted like the rest of this repository.

To see the differences, run `cargo fetch --locked` and then:

```sh
cp -r ~/.cargo/registry/src/index.crates.io-*/vt100-0.18.1/src /tmp/vt100
rustfmt --edition 2021 /tmp/vt100/lib.rs
diff -r /tmp/vt100 crates/termlens/src/vt
```
