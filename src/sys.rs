//! What differs between systems: how a directory is opened for a lookup to
//! go through it, and how the last component is opened without following a
//! link.
//!
//! Directories are opened through `oscall`: with `O_PATH` on Linux, so that
//! a lookup needs only search permission, as the kernel's own does, and for
//! reading elsewhere.

use oscall::fs::{Metadata, OpenOptions as SysOptions};
use oscall::{BorrowedHandle, OwnedHandle, Result};

use crate::options::OpenOptions;

#[cfg(any(target_os = "linux", target_os = "fullrust"))]
#[path = "sys/linux.rs"]
mod imp;

#[cfg(not(any(target_os = "linux", target_os = "fullrust")))]
#[path = "sys/other.rs"]
mod imp;

#[cfg(any(target_os = "linux", target_os = "fullrust"))]
pub(crate) use imp::{Target, kernel_open};

/// How a directory is opened, to go through it or to start from it.
fn dir_options() -> SysOptions {
    let options = SysOptions::new().read(true).directory(true);
    #[cfg(any(target_os = "linux", target_os = "fullrust"))]
    let options = oscall::fs::linux::OpenOptionsExt::path_only(options, true);
    options
}

/// Opens the directory `path`, following links: the starting point, which
/// the caller names and trusts.
pub(crate) fn open_root(path: &[u8]) -> Result<OwnedHandle> {
    oscall::fs::open(path, &dir_options())
}

/// Opens the directory `name` in `dir`.
pub(crate) fn open_dir_at(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    follow: bool,
) -> Result<OwnedHandle> {
    oscall::fs::open_at(dir, name, &dir_options().no_follow(!follow))
}

/// The parent of `dir`, for [`Scope::Unrestricted`](crate::Scope::Unrestricted).
/// Windows has no such call: `oscall` opens the parent of the directory's
/// current path, which is looked up again.
pub(crate) fn open_parent(dir: BorrowedHandle<'_>) -> Result<OwnedHandle> {
    oscall::fs::open_at(dir, "..", &dir_options())
}

/// Whether `c` separates components.
#[inline]
pub(crate) fn is_separator(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// Splits an absolute path into its root, as [`open_root`] takes it, and
/// what follows; `None` for a relative path.
///
/// On Windows: `\foo` is under the root of the current drive, `C:\foo`,
/// `\\?\C:\foo` and `\??\C:\foo` (how a junction stores its target) under
/// that of `C:`. A UNC path, or `C:foo`, is not understood: it is refused as
/// [`ErrorKind::Unsupported`](oscall::ErrorKind::Unsupported) by the
/// lookup, which treats it as absolute.
pub(crate) fn split_root(path: &[u8]) -> Option<(&[u8], &[u8])> {
    #[cfg(windows)]
    {
        let rest = path
            .strip_prefix(br"\\?\")
            .or_else(|| path.strip_prefix(br"\??\"))
            .unwrap_or(path);
        if let [drive, b':', sep, ..] = rest
            && drive.is_ascii_alphabetic()
            && is_separator(*sep)
        {
            let offset = path.len() - rest.len();
            return Some((&path[offset..offset + 3], &rest[3..]));
        }
        if rest.len() >= 2 && rest[1] == b':' || rest.len() != path.len() {
            // `C:foo`, or a prefix that is not a drive.
            return Some((b"", path));
        }
        if path.starts_with(br"\\") || path.starts_with(b"//") {
            return Some((b"", path));
        }
    }
    match path.first() {
        Some(&c) if is_separator(c) => Some((&path[..1], &path[1..])),
        _ => None,
    }
}

/// The metadata of what a handle is open on.
#[inline]
pub(crate) fn metadata(handle: BorrowedHandle<'_>) -> Result<Metadata> {
    oscall::fs::handle_metadata(handle)
}

/// Opens `name`, in `dir`, as a directory the lookup goes through, without
/// following a link.
pub(crate) fn open_step(dir: BorrowedHandle<'_>, name: &[u8]) -> Result<OwnedHandle> {
    open_dir_at(dir, name, false)
}

/// Opens `name`, in `dir`, as `options` say, without following a link.
pub(crate) fn open_last(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    options: &OpenOptions<'_>,
    directory: bool,
) -> Result<OwnedHandle> {
    if directory {
        open_dir_at(dir, name, false)
    } else {
        imp::open_file_at(dir, name, options)
    }
}
