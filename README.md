# toctou

[![CI](https://github.com/KarpelesLab/toctou/actions/workflows/ci.yml/badge.svg)](https://github.com/KarpelesLab/toctou/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/toctou.svg)](https://crates.io/crates/toctou)
[![docs.rs](https://img.shields.io/docsrs/toctou)](https://docs.rs/toctou)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Race-free filesystem access for Rust: hold directories open, look paths up
beneath them with a chosen symbolic link policy, and check what was opened
rather than what a path named.

A program that checks a path and then uses it (`stat` then `open`, "is it
under `/srv`?" then `open`) checks one file and uses whatever the path names a
moment later. Anyone who can change a directory on the way can swap in a link
in between. `toctou` closes that gap:

- a `Dir` is an open directory handle, and every path is looked up from it,
  never from the root again;
- a `Resolve` policy says where a lookup may go (`Scope::Beneath` by default,
  `InRoot`, `Unrestricted`) and which links it follows (`Follow`,
  `NoFollowLast`, `Deny`), and whether it may cross mount points;
- checks (`Check`, ready-made ones in `toctou::check`) run on the handle that
  was opened, and optionally on every directory the lookup went through.

```rust
use toctou::check::{is_file, owned_by_root_or, single_link, trusted_dir};
use toctou::{Dir, OpenOptions};

// What sshd asks of authorized_keys: every directory from the home down is
// the user's (or root's) and closed to others; the file is a plain file with
// no other name.
let home = Dir::open("/home/alice")?;
let keys = home.open_with(
    ".ssh/authorized_keys",
    &OpenOptions::new()
        .read(true)
        .check_dirs(&trusted_dir(uid))
        .check(&(is_file(), single_link(), owned_by_root_or(uid))),
)?;
```

The common cases are a single call: `dir.open_file(path)`,
`dir.create_file(path, mode)`, `dir.open_dir(path)`, `dir.create_dir(path,
mode)`, `dir.remove_file(path)`, `dir.rename(from, &to_dir, to)`...

## How

On Linux 5.6 and later the kernel does the lookup: `openat2` with
`RESOLVE_BENEATH`, `RESOLVE_IN_ROOT`, `RESOLVE_NO_SYMLINKS`,
`RESOLVE_NO_XDEV`, and `RESOLVE_NO_MAGICLINKS` always. Elsewhere, on older
kernels, and when every directory must be checked, the path is walked one
component at a time, each directory opened from the one before without
following links (`O_PATH` on Linux), links read and resolved by the walk
under the same policy, and `..` taken from the handles already open.

Files are opened non-blocking on Linux, so that a FIFO planted in place of a
file cannot hang the open, then made blocking again.

## Systems

Everything goes through [oscall](https://github.com/KarpelesLab/oscall), with
no other dependency: Linux (raw system calls, no libc), macOS, Windows and
WASI. The crate is `no_std` with `alloc`; the default `std` feature adds
conversions to `std::io::Error` and `std` paths as arguments.

## License

MIT
