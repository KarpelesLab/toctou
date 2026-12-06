//! How [`Dir::open_with`](crate::Dir::open_with) opens a file.

use core::fmt;

use oscall::ErrorKind;

use crate::{Check, Resolve, Result};

/// How to open a file, for [`Dir::open_with`](crate::Dir::open_with) and
/// [`Dir::open_dir_with`](crate::Dir::open_dir_with).
///
/// The fields are private, so that options can be added without breaking
/// anyone: start from [`new`](Self::new) and chain the setters. The common
/// cases do not need one: [`Dir::open_file`](crate::Dir::open_file),
/// [`Dir::create_file`](crate::Dir::create_file) and
/// [`Dir::open_dir`](crate::Dir::open_dir).
///
/// ```no_run
/// # #[cfg(unix)]
/// # fn main() -> toctou::Result<()> {
/// use toctou::check::{is_file, owned_by, single_link};
/// use toctou::{Dir, OpenOptions};
///
/// let home = Dir::open("/home/alice")?;
/// let config = home.open_with(
///     ".config/app.toml",
///     &OpenOptions::new().read(true).check(&(is_file(), single_link(), owned_by(1000))),
/// )?;
/// # Ok(())
/// # }
/// # #[cfg(not(unix))]
/// # fn main() {}
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct OpenOptions<'a> {
    pub(crate) read: bool,
    pub(crate) write: bool,
    pub(crate) append: bool,
    pub(crate) create: bool,
    pub(crate) create_new: bool,
    pub(crate) truncate: bool,
    pub(crate) nonblocking: bool,
    pub(crate) mode: u32,
    pub(crate) resolve: Option<Resolve>,
    pub(crate) check: Option<&'a (dyn Check + Sync)>,
    pub(crate) check_dirs: Option<&'a (dyn Check + Sync)>,
}

impl<'a> OpenOptions<'a> {
    /// Options that open nothing yet: at least one of [`read`](Self::read),
    /// [`write`](Self::write) and [`append`](Self::append) must be set.
    #[inline]
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            create: false,
            create_new: false,
            truncate: false,
            nonblocking: false,
            mode: 0o600,
            resolve: None,
            check: None,
            check_dirs: None,
        }
    }

    /// Opens the file for reading.
    #[inline]
    pub const fn read(mut self, read: bool) -> Self {
        self.read = read;
        self
    }

    /// Opens the file for writing.
    #[inline]
    pub const fn write(mut self, write: bool) -> Self {
        self.write = write;
        self
    }

    /// Opens the file for appending. Implies write access, and cannot be
    /// combined with [`truncate`](Self::truncate).
    #[inline]
    pub const fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }

    /// Creates the file if it does not exist. Needs write or append access.
    ///
    /// If the last component is a symbolic link, the file is created where
    /// it points, if the [`Resolve`] policy follows it there.
    #[inline]
    pub const fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    /// Creates the file, and fails with
    /// [`ErrorKind::AlreadyExists`] if anything has that name already, a
    /// symbolic link included: what is opened is then always a new file.
    /// Needs write or append access; [`create`](Self::create) and
    /// [`truncate`](Self::truncate) are then ignored.
    #[inline]
    pub const fn create_new(mut self, create_new: bool) -> Self {
        self.create_new = create_new;
        self
    }

    /// Empties the file if it exists. Needs write access.
    ///
    /// The file is emptied when it is opened, before a
    /// [`check`](Self::check) sees it: to check a file before changing it,
    /// open it without this and truncate the handle (`set_len`).
    #[inline]
    pub const fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    /// Leaves the handle in non-blocking mode.
    ///
    /// Files are always opened non-blocking on Linux, so that a FIFO put
    /// in the place of a file cannot block the open, and the handle is
    /// made blocking again afterwards unless this is set. Elsewhere the
    /// open itself may still block on a FIFO: check the file's type with
    /// [`Dir::symlink_metadata`](crate::Dir::symlink_metadata) first if
    /// that matters, knowing that the check and the open are then two
    /// steps.
    #[inline]
    pub const fn nonblocking(mut self, nonblocking: bool) -> Self {
        self.nonblocking = nonblocking;
        self
    }

    /// The Unix permission bits a file is created with, if it is created;
    /// `0o600` by default (not `std`'s `0o666`). The process's `umask` is
    /// applied to them.
    #[inline]
    pub const fn mode(mut self, mode: u32) -> Self {
        self.mode = mode;
        self
    }

    /// Looks the path up with `resolve` instead of the directory's own
    /// policy.
    #[inline]
    pub const fn resolve(mut self, resolve: Resolve) -> Self {
        self.resolve = Some(resolve);
        self
    }

    /// Checks what was opened, through its handle, before returning it:
    /// a failure closes it and returns [`Error::Check`](crate::Error::Check).
    #[inline]
    pub const fn check(mut self, check: &'a (dyn Check + Sync)) -> Self {
        self.check = Some(check);
        self
    }

    /// Checks every directory the lookup goes through, the starting one
    /// included and the one opened (by
    /// [`Dir::open_dir_with`](crate::Dir::open_dir_with)) excluded, as it
    /// goes: a failure stops it with [`Error::Check`](crate::Error::Check).
    /// With [`check::trusted_dir`](crate::check::trusted_dir), what is
    /// opened can only have been put there by trusted users.
    ///
    /// The path is then walked one component at a time, even where the
    /// kernel could look it up in one call.
    #[inline]
    pub const fn check_dirs(mut self, check: &'a (dyn Check + Sync)) -> Self {
        self.check_dirs = Some(check);
        self
    }

    /// The checks that do not depend on the system.
    pub(crate) fn validate(&self) -> Result<()> {
        let writes = self.write || self.append;
        let truncate = self.truncate && !self.create_new;
        let valid = (self.read || writes)
            && (writes || !(self.create || self.create_new || self.truncate))
            && !(truncate && (self.append || !self.write));
        if valid {
            Ok(())
        } else {
            Err(ErrorKind::InvalidInput.into())
        }
    }
}

impl Default for OpenOptions<'_> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OpenOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenOptions")
            .field("read", &self.read)
            .field("write", &self.write)
            .field("append", &self.append)
            .field("create", &self.create)
            .field("create_new", &self.create_new)
            .field("truncate", &self.truncate)
            .field("nonblocking", &self.nonblocking)
            .field("mode", &format_args!("{:#o}", self.mode))
            .field("resolve", &self.resolve)
            .field("check", &self.check.is_some())
            .field("check_dirs", &self.check_dirs.is_some())
            .finish()
    }
}
