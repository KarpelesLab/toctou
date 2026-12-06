//! macOS, Windows and WASI: files are opened through `oscall`, which cannot
//! ask for `O_NONBLOCK` at open time yet.

use oscall::fs::OpenOptions as SysOptions;
use oscall::{BorrowedHandle, OwnedHandle, Result};

use crate::options::OpenOptions;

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
