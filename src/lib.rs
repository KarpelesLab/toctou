//! Race-free filesystem access: hold directories open, look paths up
//! beneath them, and check what was opened rather than what a path named.
//!
//! # The problem
//!
//! A program that checks a path and then uses it (`stat` then `open`,
//! `lstat` then `unlink`, "is it under `/srv`?" then `open`) checks one file
//! and uses whatever the path names a moment later: anyone who can change a
//! directory on the way can swap a symbolic link or a directory in between.
//! That is a time-of-check to time-of-use race, and it is how a privileged
//! process gets tricked into reading `/etc/shadow` or overwriting a file of
//! another user.
//!
//! # The approach
//!
//! - A [`Dir`] is an open directory. Paths are looked up from it, never from
//!   the root again, under a [`Resolve`] policy: where the lookup may go
//!   ([`Scope`]: beneath the directory by default) and which symbolic links
//!   it follows ([`Symlinks`]).
//! - Checks ([`Check`], with ready-made ones in [`check`]) run on the handle
//!   that was opened, so what they accept is what is read or written.
//!   [`OpenOptions::check_dirs`] checks every directory on the way, so that
//!   a file can only have been reached through directories trusted users
//!   control.
//! - Operations on a name (remove, rename, link, create a directory) open
//!   the directory the name is in, and act on the name there.
//!
//! On Linux 5.6 and later the kernel does the lookup (`openat2` with
//! `RESOLVE_BENEATH`, `RESOLVE_IN_ROOT`, `RESOLVE_NO_SYMLINKS`...).
//! Elsewhere, on older kernels, and when every directory must be checked,
//! the path is walked one component at a time, each directory opened from
//! the one before without following links, and links resolved by the walk
//! itself under the same policy.
//!
//! ```no_run
//! # #[cfg(unix)]
//! # fn main() -> toctou::Result<()> {
//! use toctou::check::{is_file, owned_by_root_or, single_link, trusted_dir};
//! use toctou::{Dir, OpenOptions};
//!
//! # let uid = 1000;
//! // A root daemon reading a user's file, the way sshd reads
//! // authorized_keys: every directory from the home down must be the
//! // user's (or root's) and closed to others, and the file a plain file
//! // with no other name.
//! let home = Dir::open("/home/alice")?;
//! let keys = home.open_with(
//!     ".ssh/authorized_keys",
//!     &OpenOptions::new()
//!         .read(true)
//!         .check_dirs(&trusted_dir(uid))
//!         .check(&(is_file(), single_link(), owned_by_root_or(uid))),
//! )?;
//! # Ok(())
//! # }
//! # #[cfg(not(unix))]
//! # fn main() {}
//! ```
//!
//! # Systems
//!
//! Everything goes through [`oscall`], which talks to the system directly:
//! Linux (raw system calls), macOS, Windows and WASI. On Windows, `\` and
//! `/` both separate components, and a junction is a link like any other.
//! The checks of ownership and permission bits are those of Linux and
//! macOS.
//!
//! # Stability
//!
//! Every public type can grow: the structures are `#[non_exhaustive]` with
//! private fields, built through constructors and setters, and so are the
//! enums. [`oscall`] is a public dependency (handles, metadata, error
//! kinds), re-exported as [`toctou::oscall`](oscall): moving to an
//! incompatible `oscall` is a breaking release of this crate too.
#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod check;
mod dir;
mod error;
mod options;
mod resolve;
mod sys;
mod walk;

pub use check::Check;
pub use dir::Dir;
pub use error::{CheckFailure, Error, Result};
pub use options::OpenOptions;
pub use oscall;
pub use oscall::fs::Metadata;
pub use resolve::{Resolve, Scope, Symlinks};
