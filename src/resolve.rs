//! How a path is looked up under a directory.

/// Where a lookup may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Scope {
    /// Never above the starting directory. An absolute path, a `..` that
    /// would climb above it or a symbolic link that leads out of it fail
    /// with [`ErrorKind::CrossesDevices`](oscall::ErrorKind::CrossesDevices).
    /// `RESOLVE_BENEATH`.
    Beneath,
    /// The starting directory is the root, as for a process `chroot`ed into
    /// it: an absolute path or link target starts from it, and `..` above
    /// it stays there. `RESOLVE_IN_ROOT`.
    InRoot,
    /// Anywhere, as an ordinary lookup goes. Only the symbolic link policy
    /// applies.
    Unrestricted,
}

/// Which symbolic links a lookup follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Symlinks {
    /// All of them, within the [`Scope`].
    Follow,
    /// Those met on the way, not one in the last component: opening it
    /// fails with [`ErrorKind::FilesystemLoop`](oscall::ErrorKind::FilesystemLoop),
    /// and metadata describes the link itself. `O_NOFOLLOW`.
    NoFollowLast,
    /// None: any link on the way fails with
    /// [`ErrorKind::FilesystemLoop`](oscall::ErrorKind::FilesystemLoop).
    /// `RESOLVE_NO_SYMLINKS`.
    Deny,
}

/// A lookup policy: a [`Scope`], a [`Symlinks`] policy, and whether mount
/// points may be crossed.
///
/// Every [`Dir`](crate::Dir) has one, which its operations use unless
/// [`OpenOptions::resolve`](crate::OpenOptions::resolve) says otherwise.
/// The default, [`Resolve::new`], keeps lookups beneath the directory and
/// follows the symbolic links that stay there.
///
/// ```
/// use toctou::{Resolve, Scope, Symlinks};
///
/// const STRICT: Resolve = Resolve::new().symlinks(Symlinks::Deny).same_mount(true);
/// const CHROOT: Resolve = Resolve::new().scope(Scope::InRoot);
/// ```
///
/// Magic links (`/proc/self/fd/*` and the like) are never followed as
/// such: their target is read as an ordinary path, which the scope
/// confines like any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Resolve {
    pub(crate) scope: Scope,
    pub(crate) symlinks: Symlinks,
    pub(crate) same_mount: bool,
    pub(crate) userspace: bool,
}

impl Resolve {
    /// [`Scope::Beneath`], [`Symlinks::Follow`], mount points may be
    /// crossed.
    #[inline]
    pub const fn new() -> Self {
        Self {
            scope: Scope::Beneath,
            symlinks: Symlinks::Follow,
            same_mount: false,
            userspace: false,
        }
    }

    /// Sets where the lookup may go.
    #[inline]
    pub const fn scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    /// Sets which symbolic links are followed.
    #[inline]
    pub const fn symlinks(mut self, symlinks: Symlinks) -> Self {
        self.symlinks = symlinks;
        self
    }

    /// Whether every component must be on the filesystem of the starting
    /// directory: crossing a mount point (a bind mount included) then fails
    /// with [`ErrorKind::CrossesDevices`](oscall::ErrorKind::CrossesDevices).
    /// `RESOLVE_NO_XDEV`.
    #[inline]
    pub const fn same_mount(mut self, same_mount: bool) -> Self {
        self.same_mount = same_mount;
        self
    }

    /// Whether to walk the path one component at a time even where the
    /// kernel can resolve it in one call (`openat2` on Linux 5.6 and
    /// later). The result is the same; this is for testing, and for
    /// systems whose `openat2` misbehaves.
    ///
    /// The walk is always used where the kernel cannot do the lookup, and
    /// when [`OpenOptions::check_dirs`](crate::OpenOptions::check_dirs) asks
    /// to see every directory on the way.
    #[inline]
    pub const fn userspace(mut self, userspace: bool) -> Self {
        self.userspace = userspace;
        self
    }

    /// The scope.
    #[inline]
    pub const fn get_scope(&self) -> Scope {
        self.scope
    }

    /// The symbolic link policy.
    #[inline]
    pub const fn get_symlinks(&self) -> Symlinks {
        self.symlinks
    }

    /// Whether mount points are refused.
    #[inline]
    pub const fn get_same_mount(&self) -> bool {
        self.same_mount
    }

    /// This policy, for looking up the directory a path's last component is
    /// in: that directory is on the way, so its own link is followed under
    /// [`Symlinks::NoFollowLast`].
    pub(crate) const fn for_parent(mut self) -> Self {
        if matches!(self.symlinks, Symlinks::NoFollowLast) {
            self.symlinks = Symlinks::Follow;
        }
        self
    }
}

impl Default for Resolve {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}
