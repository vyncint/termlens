# The source of `vt100`, carried inside termlens

[`vt100`](https://crates.io/crates/vt100/0.18.1) is the crate that reads what a
terminal program writes and keeps the screen it draws. Jesse Luehrs wrote it.

This folder holds version 0.18.1 as crates.io serves it, not one byte changed:

- the eleven files of its `src/` folder;
- its licence, MIT, in
  [`LICENSE`](https://github.com/vyncint/termlens/blob/main/crates/termlens/src/vt/LICENSE).

Nothing uses these files yet: termlens is still built with the crate. The next
commits take them into use, and this page will list what they change.
[Issue 987](https://github.com/vyncint/termlens/issues/987) says why termlens
carries a copy.

To compare the folder with the crate, run `cargo fetch --locked` and then:

```sh
diff -r ~/.cargo/registry/src/index.crates.io-*/vt100-0.18.1/src crates/termlens/src/vt
```

It should name two files, both only here: `LICENSE` and this page.
