//! Linux: `openat` with `O_PATH` for the walk, `openat2` to let the kernel
//! do the whole lookup.
//!
//! `openat2` is called through `oscall::raw` until `oscall` has it.

use core::sync::atomic::{AtomicBool, Ordering};

use oscall::raw::linux::{errno, syscall};
use oscall::{BorrowedHandle, Error, ErrorKind, OwnedHandle, Result};

use crate::options::OpenOptions;
use crate::resolve::{Resolve, Scope, Symlinks};

// include/uapi/asm-generic/fcntl.h
const O_WRONLY: usize = 0o1;
const O_RDWR: usize = 0o2;
const O_CREAT: usize = 0o100;
const O_EXCL: usize = 0o200;
const O_NOCTTY: usize = 0o400;
const O_TRUNC: usize = 0o1000;
const O_APPEND: usize = 0o2000;
const O_NONBLOCK: usize = 0o4000;
const O_CLOEXEC: usize = 0o2000000;
const O_PATH: usize = 0o10000000;

// arch/arm/include/uapi/asm/fcntl.h, arch/arm64/include/uapi/asm/fcntl.h
#[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
mod arch {
    pub(super) const O_DIRECTORY: usize = 0o40000;
    pub(super) const O_NOFOLLOW: usize = 0o100000;
    pub(super) const O_LARGEFILE: usize = 0o400000;
}
#[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
mod arch {
    pub(super) const O_DIRECTORY: usize = 0o200000;
    pub(super) const O_NOFOLLOW: usize = 0o400000;
    pub(super) const O_LARGEFILE: usize = 0o100000;
}
use arch::*;

/// What every open of a file needs: private to the process, never the
/// controlling terminal, and on 32-bit targets allowed past 2 GiB (64-bit
/// kernels imply it, for `openat2` too).
const O_BASE: usize = if cfg!(target_pointer_width = "32") {
    O_CLOEXEC | O_NOCTTY | O_LARGEFILE
} else {
    O_CLOEXEC | O_NOCTTY
};

/// A directory to go through: no access is asked, only search permission
/// is needed.
const O_DIR: usize = O_PATH | O_DIRECTORY | O_CLOEXEC;

const AT_FDCWD: i32 = -100;

// include/uapi/linux/openat2.h
const RESOLVE_NO_XDEV: u64 = 0x01;
const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;
const RESOLVE_IN_ROOT: u64 = 0x10;

/// `struct open_how`.
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

/// How many times a lookup `openat2` asks to retry (`EAGAIN`, after a
/// concurrent rename or mount) is tried before the walk takes over.
const RETRIES: usize = 8;

/// Cleared when the kernel turns out not to have `openat2`.
static OPENAT2: AtomicBool = AtomicBool::new(true);

fn openat(dir: i32, path: &[u8], flags: usize, mode: u32) -> Result<OwnedHandle> {
    oscall::raw::with_cstr(path, |path| {
        loop {
            // SAFETY: `path` is a valid C string; the descriptor returned is
            // new and owned by nobody else.
            match unsafe { syscall!(OPENAT, dir, path.as_ptr(), flags, mode) } {
                Ok(fd) => return Ok(unsafe { OwnedHandle::from_raw(fd as i32) }),
                Err(e) if e.raw_os_error() == errno::EINTR => continue,
                Err(e) => return Err(e),
            }
        }
    })
}

/// Opens the directory `path`, following links: the starting point, which
/// the caller names and trusts.
pub(crate) fn open_root(path: &[u8]) -> Result<OwnedHandle> {
    openat(AT_FDCWD, path, O_DIR, 0)
}

/// Opens the directory `name` in `dir`.
pub(crate) fn open_dir_at(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    follow: bool,
) -> Result<OwnedHandle> {
    let nofollow = if follow { 0 } else { O_NOFOLLOW };
    openat(dir.as_raw(), name, O_DIR | nofollow, 0)
}

/// The parent of `dir`, for [`Scope::Unrestricted`].
pub(crate) fn open_parent(dir: BorrowedHandle<'_>) -> Result<OwnedHandle> {
    open_dir_at(dir, b"..", true)
}

/// The flags of `open` for `options`.
fn file_flags(options: &OpenOptions<'_>) -> usize {
    let writes = options.write || options.append;
    let mut flags = O_BASE | O_NONBLOCK;
    flags |= match (options.read, writes) {
        (true, true) => O_RDWR,
        (false, true) => O_WRONLY,
        _ => 0,
    };
    if options.append {
        flags |= O_APPEND;
    }
    if options.create_new {
        flags |= O_CREAT | O_EXCL;
    } else {
        if options.create {
            flags |= O_CREAT;
        }
        if options.truncate {
            flags |= O_TRUNC;
        }
    }
    flags
}

/// The handle of a file just opened with `O_NONBLOCK`, which keeps a FIFO
/// from blocking the open: blocking again unless asked otherwise.
fn finish_file(handle: OwnedHandle, options: &OpenOptions<'_>) -> Result<OwnedHandle> {
    if !options.nonblocking {
        oscall::io::set_nonblocking(&handle, false)?;
    }
    Ok(handle)
}

/// Opens the file `name` in `dir`, without following a link.
pub(crate) fn open_file_at(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    options: &OpenOptions<'_>,
) -> Result<OwnedHandle> {
    let handle = openat(
        dir.as_raw(),
        name,
        file_flags(options) | O_NOFOLLOW,
        options.mode,
    )?;
    finish_file(handle, options)
}

/// What the kernel is asked to open.
pub(crate) enum Target<'a, 'o> {
    /// A file, as the options say.
    File(&'a OpenOptions<'o>),
    /// A directory, to go through or to list.
    Dir,
    /// Anything, to describe it: what a link that is not followed is
    /// opened as.
    Any,
}

/// Lets the kernel look `path` up under `dir` and open it: `openat2`.
///
/// `None` when the kernel cannot (too old, or `openat2` filtered out) or
/// keeps asking to retry: the walk must do it.
pub(crate) fn kernel_open(
    dir: BorrowedHandle<'_>,
    path: &[u8],
    target: Target<'_, '_>,
    resolve: Resolve,
) -> Option<Result<OwnedHandle>> {
    if !OPENAT2.load(Ordering::Relaxed) {
        return None;
    }
    let (mut flags, mode) = match target {
        Target::File(options) => (file_flags(options), options.mode),
        Target::Dir => (O_DIR, 0),
        Target::Any => (O_PATH | O_CLOEXEC, 0),
    };
    let mut how_resolve = RESOLVE_NO_MAGICLINKS;
    how_resolve |= match resolve.scope {
        Scope::Beneath => RESOLVE_BENEATH,
        Scope::InRoot => RESOLVE_IN_ROOT,
        Scope::Unrestricted => 0,
    };
    // A directory whose last component is a link not to follow: opened
    // without `O_DIRECTORY`, which would report the link as `ENOTDIR`, to
    // be told apart below.
    let link_check = matches!(target, Target::Dir) && resolve.symlinks == Symlinks::NoFollowLast;
    if link_check {
        flags &= !O_DIRECTORY;
    }
    match resolve.symlinks {
        Symlinks::Follow => {}
        Symlinks::NoFollowLast => flags |= O_NOFOLLOW,
        Symlinks::Deny => how_resolve |= RESOLVE_NO_SYMLINKS,
    }
    if resolve.same_mount {
        how_resolve |= RESOLVE_NO_XDEV;
    }
    // The mode must be zero unless a file may be created.
    let mode = if flags & O_CREAT != 0 { mode } else { 0 };
    let how = OpenHow {
        flags: flags as u64,
        mode: u64::from(mode),
        resolve: how_resolve,
    };
    let result = oscall::raw::with_cstr(path, |path| {
        let mut retries = 0;
        loop {
            // SAFETY: `path` is a valid C string and `how` a valid
            // `struct open_how` of the size given; the descriptor returned
            // is new and owned by nobody else.
            let ret = unsafe {
                syscall!(
                    OPENAT2,
                    dir.as_raw(),
                    path.as_ptr(),
                    &raw const how,
                    size_of::<OpenHow>()
                )
            };
            match ret {
                // SAFETY: as above.
                Ok(fd) => return Ok(Some(unsafe { OwnedHandle::from_raw(fd as i32) })),
                Err(e) if e.raw_os_error() == errno::EINTR => {}
                Err(e) if e.raw_os_error() == errno::EAGAIN && retries < RETRIES => retries += 1,
                Err(e) if e.raw_os_error() == errno::EAGAIN => return Ok(None),
                Err(e) if e.raw_os_error() == errno::ENOSYS => {
                    OPENAT2.store(false, Ordering::Relaxed);
                    return Ok(None);
                }
                // What a seccomp filter that does not know the call
                // answers (container runtimes did): the walk gets the real
                // answer, but the call is not given up for good, as a real
                // EPERM is possible too.
                Err(e) if e.raw_os_error() == errno::EPERM => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    });
    match result {
        Ok(None) => None,
        Ok(Some(handle)) => Some(match target {
            Target::File(options) => finish_file(handle, options),
            Target::Dir if link_check => match oscall::fs::handle_metadata(&handle) {
                Ok(metadata) if metadata.is_dir() => Ok(handle),
                Ok(metadata) if metadata.is_symlink() => Err(ErrorKind::FilesystemLoop.into()),
                Ok(_) => Err(ErrorKind::NotADirectory.into()),
                Err(e) => Err(e),
            },
            _ => Ok(handle),
        }),
        Err(e) => Some(Err::<OwnedHandle, Error>(e)),
    }
}
