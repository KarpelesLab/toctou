//! An open directory, and everything done under it.

use alloc::vec::Vec;
use core::fmt;

use oscall::fs::Metadata;
use oscall::{AsHandle, AsPath, BorrowedHandle, ErrorKind, OwnedHandle};

use crate::options::OpenOptions;
use crate::resolve::{Resolve, Symlinks};
use crate::walk::{DirHandle, Last, Walk, link_target};
use crate::{Check, Result, sys};

/// An open directory, under which paths are looked up.
///
/// The handle keeps naming the same directory whatever is renamed or
/// replaced above it, and every path given to its methods is looked up from
/// it, with its [`Resolve`] policy: by default beneath it, following only
/// the symbolic links that stay there. Nothing is looked up by full path
/// twice, so what is checked is what is used.
///
/// ```no_run
/// use toctou::check::{is_file, only_owner_writes};
/// use toctou::Dir;
///
/// # fn main() -> toctou::Result<()> {
/// let site = Dir::open("/srv/www")?;
/// // Whatever links are planted under /srv/www, this stays under it.
/// let page = site.open_file("blog/index.html")?;
/// # Ok(())
/// # }
/// ```
///
/// On Linux the handle is opened with `O_PATH`: it can be looked up from,
/// described and listed ([`list`](Self::list)), and searching it needs no
/// read permission. Elsewhere it is open for reading.
pub struct Dir {
    handle: OwnedHandle,
    resolve: Resolve,
}

impl Dir {
    /// Opens the directory `path`, the way an ordinary lookup does: what
    /// leads to it is trusted. Its policy is [`Resolve::new`].
    pub fn open<P: AsPath + ?Sized>(path: &P) -> Result<Self> {
        Ok(Self {
            handle: sys::open_root(path.as_path_bytes())?,
            resolve: Resolve::new(),
        })
    }

    /// The directory `handle` is open on.
    ///
    /// Fails with [`ErrorKind::NotADirectory`] if it is something else.
    pub fn from_handle(handle: OwnedHandle) -> Result<Self> {
        if !sys::metadata(handle.as_handle())?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        Ok(Self {
            handle,
            resolve: Resolve::new(),
        })
    }

    /// The handle.
    #[inline]
    pub fn into_handle(self) -> OwnedHandle {
        self.handle
    }

    /// The lookup policy of this directory.
    #[inline]
    pub const fn resolve(&self) -> Resolve {
        self.resolve
    }

    /// This directory, with `resolve` as its lookup policy.
    #[inline]
    pub const fn with_resolve(mut self, resolve: Resolve) -> Self {
        self.resolve = resolve;
        self
    }

    /// Changes the lookup policy of this directory.
    #[inline]
    pub const fn set_resolve(&mut self, resolve: Resolve) {
        self.resolve = resolve;
    }

    /// Another handle on the same directory, with the same policy.
    pub fn try_clone(&self) -> Result<Self> {
        Ok(Self {
            handle: oscall::io::duplicate(&self.handle)?,
            resolve: self.resolve,
        })
    }

    /// The metadata of this directory.
    pub fn metadata(&self) -> Result<Metadata> {
        Ok(sys::metadata(self.handle.as_handle())?)
    }

    /// Runs `check` on this directory.
    pub fn check<C: Check + ?Sized>(&self, check: &C) -> Result<()> {
        Ok(check.check(&self.metadata()?)?)
    }

    /// Lists this directory.
    pub fn list(&self) -> Result<oscall::fs::Dir> {
        Ok(oscall::fs::Dir::open_at(&self.handle, ".")?)
    }

    /// Opens the file `path` for reading.
    pub fn open_file<P: AsPath + ?Sized>(&self, path: &P) -> Result<OwnedHandle> {
        const READ: OpenOptions<'static> = OpenOptions::new().read(true);
        self.open_with(path, &READ)
    }

    /// Creates the file `path`, for writing, with the permission bits
    /// `mode` (less the `umask`). Fails with [`ErrorKind::AlreadyExists`]
    /// if anything has that name already, a symbolic link included.
    pub fn create_file<P: AsPath + ?Sized>(&self, path: &P, mode: u32) -> Result<OwnedHandle> {
        self.open_with(
            path,
            &OpenOptions::new().write(true).create_new(true).mode(mode),
        )
    }

    /// Opens the directory `path`, with this directory's policy.
    pub fn open_dir<P: AsPath + ?Sized>(&self, path: &P) -> Result<Self> {
        self.open_dir_with(path, &OpenOptions::new())
    }

    /// Opens the file `path` as `options` say.
    ///
    /// A file whose last component is a link the policy does not follow
    /// fails with [`ErrorKind::FilesystemLoop`]. A directory opened this
    /// way, for reading, is open on its content, unlike [`open_dir`]'s.
    ///
    /// [`open_dir`]: Self::open_dir
    pub fn open_with<P: AsPath + ?Sized>(
        &self,
        path: &P,
        options: &OpenOptions<'_>,
    ) -> Result<OwnedHandle> {
        options.validate()?;
        let handle = self.lookup(path.as_path_bytes(), options, false)?;
        if let Some(check) = options.check {
            check.check(&sys::metadata(handle.as_handle())?)?;
        }
        Ok(handle)
    }

    /// Opens the directory `path`. Only the lookup options are used:
    /// [`resolve`](OpenOptions::resolve), which also becomes the policy of
    /// the directory returned, [`check`](OpenOptions::check) and
    /// [`check_dirs`](OpenOptions::check_dirs).
    pub fn open_dir_with<P: AsPath + ?Sized>(
        &self,
        path: &P,
        options: &OpenOptions<'_>,
    ) -> Result<Self> {
        let handle = self.lookup(path.as_path_bytes(), options, true)?;
        let dir = Self {
            handle,
            resolve: options.resolve.unwrap_or(self.resolve),
        };
        if let Some(check) = options.check {
            dir.check(check)?;
        }
        Ok(dir)
    }

    /// Opens `path`, as a directory or as `options` say.
    fn lookup(
        &self,
        path: &[u8],
        options: &OpenOptions<'_>,
        directory: bool,
    ) -> Result<OwnedHandle> {
        let resolve = options.resolve.unwrap_or(self.resolve);
        #[cfg(any(target_os = "linux", target_os = "fullrust"))]
        if options.check_dirs.is_none() && !resolve.userspace {
            let target = if directory {
                sys::Target::Dir
            } else {
                sys::Target::File(options)
            };
            if let Some(result) = sys::kernel_open(self.handle.as_handle(), path, target, resolve) {
                return Ok(result?);
            }
        }
        let handle = Walk::new(self.handle.as_handle(), resolve, options.check_dirs).run(
            path,
            |dir, name, _| match sys::open_last(dir, name, options, directory) {
                Ok(handle) => Ok(Last::Done(handle)),
                Err(error) => Ok(Last::Link(link_target(dir, name, error)?)),
            },
        )?;
        self.same_mount(resolve, &sys::metadata(handle.as_handle())?)?;
        Ok(handle)
    }

    /// Refuses what the walk found on another filesystem, under
    /// [`Resolve::same_mount`].
    fn same_mount(&self, resolve: Resolve, metadata: &Metadata) -> Result<()> {
        if resolve.same_mount && metadata.device() != self.metadata()?.device() {
            return Err(ErrorKind::CrossesDevices.into());
        }
        Ok(())
    }

    /// The metadata of what `path` names, following a link in its last
    /// component as the policy says: under [`Symlinks::NoFollowLast`], a
    /// link is described itself.
    pub fn metadata_at<P: AsPath + ?Sized>(&self, path: &P) -> Result<Metadata> {
        let path = path.as_path_bytes();
        #[cfg(any(target_os = "linux", target_os = "fullrust"))]
        if !self.resolve.userspace
            && let Some(result) = sys::kernel_open(
                self.handle.as_handle(),
                path,
                sys::Target::Any,
                self.resolve,
            )
        {
            return Ok(sys::metadata(result?.as_handle())?);
        }
        let metadata = Walk::new(self.handle.as_handle(), self.resolve, None).run(
            path,
            |dir, name, symlinks| {
                let metadata = oscall::fs::symlink_metadata_at(dir, name)?;
                if !metadata.is_symlink() {
                    return Ok(Last::Done(metadata));
                }
                match symlinks {
                    Symlinks::NoFollowLast => Ok(Last::Done(metadata)),
                    _ => Ok(Last::Link(oscall::fs::read_link_at_vec(dir, name)?)),
                }
            },
        )?;
        self.same_mount(self.resolve, &metadata)?;
        Ok(metadata)
    }

    /// The metadata of what `path` names, never following a link in its
    /// last component.
    pub fn symlink_metadata<P: AsPath + ?Sized>(&self, path: &P) -> Result<Metadata> {
        let (dir, name) = self.parent(path.as_path_bytes())?;
        Ok(oscall::fs::symlink_metadata_at(&dir, &name)?)
    }

    /// Creates the directory `path`, with the permission bits `mode` (less
    /// the `umask`).
    pub fn create_dir<P: AsPath + ?Sized>(&self, path: &P, mode: u32) -> Result<()> {
        let (dir, name) = self.parent(path.as_path_bytes())?;
        Ok(oscall::fs::create_dir_at_with_mode(&dir, &name, mode)?)
    }

    /// Removes the file `path`; a link is removed, not what it points to.
    pub fn remove_file<P: AsPath + ?Sized>(&self, path: &P) -> Result<()> {
        let (dir, name) = self.parent(path.as_path_bytes())?;
        Ok(oscall::fs::remove_file_at(&dir, &name)?)
    }

    /// Removes the empty directory `path`.
    pub fn remove_dir<P: AsPath + ?Sized>(&self, path: &P) -> Result<()> {
        let (dir, name) = self.parent(path.as_path_bytes())?;
        Ok(oscall::fs::remove_dir_at(&dir, &name)?)
    }

    /// Renames `from` to `to`, looked up under `to_dir` with its own
    /// policy: see [`oscall::fs::rename_at`].
    pub fn rename<P: AsPath + ?Sized, Q: AsPath + ?Sized>(
        &self,
        from: &P,
        to_dir: &Dir,
        to: &Q,
    ) -> Result<()> {
        let (from_dir, from) = self.parent(from.as_path_bytes())?;
        let (to_dir, to) = to_dir.parent(to.as_path_bytes())?;
        Ok(oscall::fs::rename_at(&from_dir, &from, &to_dir, &to)?)
    }

    /// Makes `link`, looked up under `link_dir` with its own policy, a new
    /// name for the file `original`. A link in the last component of
    /// `original` is not followed: the new name is one for the link.
    pub fn hard_link<P: AsPath + ?Sized, Q: AsPath + ?Sized>(
        &self,
        original: &P,
        link_dir: &Dir,
        link: &Q,
    ) -> Result<()> {
        let (from_dir, from) = self.parent(original.as_path_bytes())?;
        let (to_dir, to) = link_dir.parent(link.as_path_bytes())?;
        Ok(oscall::fs::hard_link_at(&from_dir, &from, &to_dir, &to)?)
    }

    /// Creates the symbolic link `link`, pointing to `target`. The target
    /// is stored as it is: where it leads is only decided when a lookup
    /// follows it, under that lookup's policy.
    pub fn symlink<P: AsPath + ?Sized, Q: AsPath + ?Sized>(
        &self,
        target: &P,
        link: &Q,
    ) -> Result<()> {
        let (dir, name) = self.parent(link.as_path_bytes())?;
        Ok(oscall::fs::symlink_at(target, &dir, &name)?)
    }

    /// What the symbolic link `path` points to.
    pub fn read_link<P: AsPath + ?Sized>(&self, path: &P) -> Result<Vec<u8>> {
        let (dir, name) = self.parent(path.as_path_bytes())?;
        Ok(oscall::fs::read_link_at_vec(&dir, &name)?)
    }

    /// Opens the directory the last component of `path` is in, and returns
    /// it with that component, for the operations that act on a name in a
    /// directory.
    ///
    /// The last component must be a name: [`ErrorKind::InvalidInput`] for
    /// `.` or `..`. Separators after it are ignored.
    fn parent(&self, path: &[u8]) -> Result<(DirHandle<'_>, Vec<u8>)> {
        let trimmed = match path.iter().rposition(|&c| !sys::is_separator(c)) {
            Some(end) => &path[..=end],
            None if path.is_empty() => return Err(ErrorKind::NotFound.into()),
            None => return Err(ErrorKind::InvalidInput.into()),
        };
        let (parent, name) = match trimmed.iter().rposition(|&c| sys::is_separator(c)) {
            Some(at) => (Some(&trimmed[..=at]), &trimmed[at + 1..]),
            None => (None, trimmed),
        };
        if matches!(name, b"." | b"..") {
            return Err(ErrorKind::InvalidInput.into());
        }
        let dir = match parent {
            None => DirHandle::Borrowed(self.handle.as_handle()),
            Some(parent) => {
                const OPTIONS: OpenOptions<'static> = OpenOptions::new();
                let options = OPTIONS.resolve(self.resolve.for_parent());
                DirHandle::Owned(self.lookup(parent, &options, true)?)
            }
        };
        Ok((dir, name.to_vec()))
    }
}

impl AsHandle for Dir {
    #[inline]
    fn as_handle(&self) -> BorrowedHandle<'_> {
        self.handle.as_handle()
    }
}

impl fmt::Debug for Dir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dir")
            .field("handle", &self.handle)
            .field("resolve", &self.resolve)
            .finish()
    }
}
