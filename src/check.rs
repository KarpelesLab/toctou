//! Checks on what was opened.
//!
//! A [`Check`] looks at the [`Metadata`] of an open handle, never at a path:
//! what it accepts is what the handle refers to, whatever the path names by
//! the time the answer is used. [`OpenOptions::check`] runs one on the file
//! just opened, [`OpenOptions::check_dirs`] on every directory a lookup goes
//! through, and [`Dir::check`] on a directory already open.
//!
//! A tuple of checks is a check that passes when they all do, so they
//! combine without a helper:
//!
//! ```
//! use toctou::check::{is_file, not_writable_by_others, single_link};
//! use toctou::Check;
//!
//! let check = (is_file(), single_link(), not_writable_by_others());
//! # fn takes(_: &dyn Check) {}
//! # takes(&check);
//! ```
//!
//! Any `Fn(&Metadata) -> Result<(), CheckFailure>` is a check too.
//!
//! [`OpenOptions::check`]: crate::OpenOptions::check
//! [`OpenOptions::check_dirs`]: crate::OpenOptions::check_dirs
//! [`Dir::check`]: crate::Dir::check

use oscall::fs::{FileType, Metadata};

use crate::CheckFailure;

/// A test that what was opened is what was meant: see
/// [the module's documentation](self).
pub trait Check {
    /// Accepts or refuses the file `metadata` describes.
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure>;
}

impl<F: Fn(&Metadata) -> Result<(), CheckFailure>> Check for F {
    #[inline]
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
        self(metadata)
    }
}

macro_rules! tuple_check {
    ($($name:ident),+) => {
        impl<$($name: Check),+> Check for ($($name,)+) {
            #[inline]
            #[allow(non_snake_case)]
            fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
                let ($($name,)+) = self;
                $($name.check(metadata)?;)+
                Ok(())
            }
        }
    };
}

tuple_check!(A);
tuple_check!(A, B);
tuple_check!(A, B, C);
tuple_check!(A, B, C, D);
tuple_check!(A, B, C, D, E);
tuple_check!(A, B, C, D, E, F);
tuple_check!(A, B, C, D, E, F, G);
tuple_check!(A, B, C, D, E, F, G, H);

/// Accepts one kind of file: see [`is_file`] and [`is_dir`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IsType(FileType);

/// Accepts a regular file.
#[inline]
pub const fn is_file() -> IsType {
    IsType(FileType::File)
}

/// Accepts a directory.
#[inline]
pub const fn is_dir() -> IsType {
    IsType(FileType::Directory)
}

impl Check for IsType {
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
        if metadata.file_type() == self.0 {
            Ok(())
        } else if self.0 == FileType::Directory {
            Err(CheckFailure::new("not a directory"))
        } else {
            Err(CheckFailure::new("not a regular file"))
        }
    }
}

/// Accepts a file with one name only: see [`single_link`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SingleLink;

/// Accepts a file that has a single hard link, which is the name it was
/// opened by.
///
/// A hard link someone else made to a file they could not otherwise reach
/// (`/etc/shadow`, a file of another user) has two: this refuses it. For a
/// regular file; a directory always has more.
#[inline]
pub const fn single_link() -> SingleLink {
    SingleLink
}

impl Check for SingleLink {
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
        if metadata.links() == 1 {
            Ok(())
        } else {
            Err(CheckFailure::new("has more than one hard link"))
        }
    }
}

/// Accepts a file no larger than a size: see [`max_len`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MaxLen(u64);

/// Accepts a file of at most `len` bytes, so that reading it whole is
/// bounded.
#[inline]
pub const fn max_len(len: u64) -> MaxLen {
    MaxLen(len)
}

impl Check for MaxLen {
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
        if metadata.len() <= self.0 {
            Ok(())
        } else {
            Err(CheckFailure::new("too large"))
        }
    }
}

/// Accepts a file on one filesystem: see [`same_device`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SameDevice(u64);

/// Accepts a file on the filesystem `device` names, as
/// [`Metadata::device`] reports it (of a [`Dir`](crate::Dir), say).
#[inline]
pub const fn same_device(device: u64) -> SameDevice {
    SameDevice(device)
}

impl Check for SameDevice {
    fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
        if metadata.device() == self.0 {
            Ok(())
        } else {
            Err(CheckFailure::new("on another filesystem"))
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "fullrust", target_os = "macos"))]
pub use unix::*;

#[cfg(any(target_os = "linux", target_os = "fullrust", target_os = "macos"))]
mod unix {
    use oscall::fs::Metadata;
    use oscall::fs::unix::MetadataExt;

    use super::Check;
    use crate::CheckFailure;

    const S_ISUID: u32 = 0o4000;
    const S_ISGID: u32 = 0o2000;
    const S_ISVTX: u32 = 0o1000;
    const S_IWGRP: u32 = 0o020;
    const S_IWOTH: u32 = 0o002;

    /// Accepts a file owned by one of two users: see [`owned_by`] and
    /// [`owned_by_root_or`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct OwnedBy(u32, u32);

    /// Accepts a file owned by the user `uid`.
    #[inline]
    pub const fn owned_by(uid: u32) -> OwnedBy {
        OwnedBy(uid, uid)
    }

    /// Accepts a file owned by the superuser or by the user `uid`: what can
    /// be trusted on behalf of `uid`, as only those two can change it.
    #[inline]
    pub const fn owned_by_root_or(uid: u32) -> OwnedBy {
        OwnedBy(0, uid)
    }

    impl Check for OwnedBy {
        fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
            let uid = metadata.uid();
            if uid == self.0 || uid == self.1 {
                Ok(())
            } else {
                Err(CheckFailure::new("not owned by the expected user"))
            }
        }
    }

    /// Accepts a file of one group: see [`group_is`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct GroupIs(u32);

    /// Accepts a file whose group is `gid`.
    #[inline]
    pub const fn group_is(gid: u32) -> GroupIs {
        GroupIs(gid)
    }

    impl Check for GroupIs {
        fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
            if metadata.gid() == self.0 {
                Ok(())
            } else {
                Err(CheckFailure::new("not of the expected group"))
            }
        }
    }

    /// Refuses a file with some permission bits set: see [`mode_excludes`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct ModeExcludes(u32, &'static str);

    /// Refuses a file that has any of the permission bits `bits` (as in
    /// `st_mode`: `0o022`, `0o4000`...).
    #[inline]
    pub const fn mode_excludes(bits: u32) -> ModeExcludes {
        ModeExcludes(bits, "has forbidden permission bits")
    }

    /// Refuses a file its group may write to.
    #[inline]
    pub const fn not_writable_by_group() -> ModeExcludes {
        ModeExcludes(S_IWGRP, "writable by its group")
    }

    /// Refuses a file anyone may write to.
    #[inline]
    pub const fn not_writable_by_others() -> ModeExcludes {
        ModeExcludes(S_IWOTH, "writable by others")
    }

    /// Refuses a file its group or anyone may write to: only its owner (and
    /// the superuser) can then change it.
    #[inline]
    pub const fn only_owner_writes() -> ModeExcludes {
        ModeExcludes(S_IWGRP | S_IWOTH, "writable by others than its owner")
    }

    /// Refuses a set-user-ID or set-group-ID file.
    #[inline]
    pub const fn no_setid() -> ModeExcludes {
        ModeExcludes(S_ISUID | S_ISGID, "set-user-ID or set-group-ID")
    }

    impl Check for ModeExcludes {
        fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
            if metadata.raw_mode() & self.0 == 0 {
                Ok(())
            } else {
                Err(CheckFailure::new(self.1))
            }
        }
    }

    /// Accepts a directory only trusted users can change: see
    /// [`trusted_dir`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct TrustedDir {
        uid: u32,
        sticky: bool,
    }

    /// Accepts a directory owned by the superuser or by `uid`, that neither
    /// its group nor anyone else may write to: no one else can then add,
    /// remove or rename what it holds. This is what OpenSSH's `StrictModes`
    /// asks of every directory above a user's files.
    ///
    /// Give it to [`OpenOptions::check_dirs`](crate::OpenOptions::check_dirs)
    /// for every directory of a lookup to be checked.
    #[inline]
    pub const fn trusted_dir(uid: u32) -> TrustedDir {
        TrustedDir { uid, sticky: false }
    }

    impl TrustedDir {
        /// Also accepts a directory anyone may write to if it has the
        /// sticky bit and is owned by the superuser, as `/tmp` is: entries
        /// there can only be removed or renamed by their owner, so one
        /// owned by a trusted user stays in place.
        #[inline]
        pub const fn allow_sticky(mut self, sticky: bool) -> Self {
            self.sticky = sticky;
            self
        }
    }

    impl Check for TrustedDir {
        fn check(&self, metadata: &Metadata) -> Result<(), CheckFailure> {
            if !metadata.is_dir() {
                return Err(CheckFailure::new("not a directory"));
            }
            OwnedBy(0, self.uid).check(metadata)?;
            let mode = metadata.raw_mode();
            if mode & (S_IWGRP | S_IWOTH) == 0
                || (self.sticky && mode & S_ISVTX != 0 && metadata.uid() == 0)
            {
                Ok(())
            } else {
                Err(CheckFailure::new(
                    "directory writable by others than its owner",
                ))
            }
        }
    }
}
