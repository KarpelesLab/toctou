//! What the public types promise beyond their methods, checked at compile
//! time: losing one of these by accident is a breaking change that no
//! signature shows.

use toctou::{CheckFailure, Dir, Error, OpenOptions, Resolve, Scope, Symlinks};

const fn send_sync<T: Send + Sync>() {}
const fn copy<T: Copy>() {}

const _: () = {
    send_sync::<Dir>();
    send_sync::<Error>();
    send_sync::<CheckFailure>();
    send_sync::<OpenOptions<'static>>();
    send_sync::<Resolve>();
    send_sync::<Scope>();
    send_sync::<Symlinks>();
    copy::<OpenOptions<'static>>();
    copy::<Resolve>();
    copy::<Scope>();
    copy::<Symlinks>();
};

#[cfg(feature = "std")]
const _: () = {
    const fn error<T: std::error::Error + Send + Sync + 'static>() {}
    error::<Error>();
    error::<CheckFailure>();
};

/// Options are built in constants.
const _: OpenOptions<'static> = OpenOptions::new().read(true).resolve(Resolve::new());

#[test]
fn compiles() {}
