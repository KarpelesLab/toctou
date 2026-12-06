//! macOS, Windows and WASI: the walk, through `oscall`.
//!
//! Directories are opened for reading, so a lookup needs read permission
//! on them where Linux needs only search permission.

use oscall::fs::OpenOptions as SysOptions;
use oscall::{BorrowedHandle, ErrorKind, OwnedHandle, Result};

use crate::options::OpenOptions;

const DIR: SysOptions = SysOptions::new().read(true).directory(true);

/// Opens the directory `path`, following links: the starting point, which
/// the caller names and trusts.
pub(crate) fn open_root(path: &[u8]) -> Result<OwnedHandle> {
    oscall::fs::open(path, &DIR)
}

/// Opens the directory `name` in `dir`.
pub(crate) fn open_dir_at(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    follow: bool,
) -> Result<OwnedHandle> {
    oscall::fs::open_at(dir, name, &DIR.no_follow(!follow))
}

/// Opens the file `name` in `dir`, without following a link.
pub(crate) fn open_file_at(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    options: &OpenOptions<'_>,
) -> Result<OwnedHandle> {
    let sys = SysOptions::new()
        .read(options.read)
        .write(options.write)
        .append(options.append)
        .create(options.create)
        .create_new(options.create_new)
        .truncate(options.truncate)
        .mode(options.mode)
        .no_follow(true);
    let handle = oscall::fs::open_at(dir, name, &sys)?;
    if options.nonblocking {
        oscall::io::set_nonblocking(&handle, true)?;
    }
    Ok(handle)
}

/// The parent of `dir`, for [`Scope::Unrestricted`](crate::Scope::Unrestricted).
#[cfg(target_os = "macos")]
pub(crate) fn open_parent(dir: BorrowedHandle<'_>) -> Result<OwnedHandle> {
    use core::ffi::{c_char, c_int};

    // <sys/fcntl.h>
    const O_DIRECTORY: c_int = 0x100000;
    const O_CLOEXEC: c_int = 0x1000000;

    unsafe extern "C" {
        fn openat(fd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
    }

    loop {
        // SAFETY: the path is a valid C string; the descriptor returned is
        // new and owned by nobody else.
        let ret = unsafe { openat(dir.as_raw(), c"..".as_ptr(), O_DIRECTORY | O_CLOEXEC) };
        match oscall::raw::apple::cvt(ret) {
            // SAFETY: as above.
            Ok(fd) => return Ok(unsafe { OwnedHandle::from_raw(fd) }),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// The parent of `dir`: not to be had on this system, where `..` is not
/// something a handle can be opened relative to.
#[cfg(not(target_os = "macos"))]
pub(crate) fn open_parent(_dir: BorrowedHandle<'_>) -> Result<OwnedHandle> {
    Err(ErrorKind::Unsupported.into())
}
