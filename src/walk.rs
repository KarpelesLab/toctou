//! The lookup done one component at a time, in userspace.
//!
//! Every directory on the way is opened without following a link, relative
//! to the handle of the one before: no path is ever looked up twice, and
//! nothing renamed or replaced meanwhile can redirect the walk. A link met
//! on the way is read and its target walked in turn, under the same scope.
//! `..` is taken from the handles already open, never looked up, so that it
//! cannot climb out of the starting directory, except under
//! [`Scope::Unrestricted`].
//!
//! # What it cannot see
//!
//! A directory moved elsewhere after it was walked through, by someone with
//! write access to both places, takes the rest of the walk with it: the
//! kernel's `openat2` detects that and retries, this walk does not. Under
//! [`Scope::Beneath`] and [`Scope::InRoot`] what is opened then is still
//! somewhere the mover could already reach.

use alloc::vec::Vec;

use oscall::fs::Metadata;
use oscall::{AsHandle, BorrowedHandle, ErrorKind, OwnedHandle};

use crate::resolve::{Resolve, Scope, Symlinks};
use crate::{Check, Error, Result, sys};

/// How many links a lookup follows, as Linux does (`MAXSYMLINKS`).
const MAX_LINKS: u32 = 40;

/// What the last step of a walk found.
pub(crate) enum Last<T> {
    /// What it was looking for.
    Done(T),
    /// A symbolic link, to be followed: its target.
    Link(Vec<u8>),
}

/// Whether an error opening `name` without following links may mean that
/// it is a link.
pub(crate) fn maybe_link(error: oscall::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::FilesystemLoop | ErrorKind::NotADirectory | ErrorKind::TooManyLinks
    )
}

/// The target of the link `name` in `dir`, if it is one; `error` otherwise,
/// which is what opening it failed with.
pub(crate) fn link_target(
    dir: BorrowedHandle<'_>,
    name: &[u8],
    error: oscall::Error,
) -> Result<Vec<u8>> {
    if !maybe_link(error) || name == b"." {
        return Err(error.into());
    }
    oscall::fs::read_link_at_vec(dir, name).map_err(|_| error.into())
}

/// A directory handle that is either the caller's or the walk's own.
pub(crate) enum DirHandle<'a> {
    Borrowed(BorrowedHandle<'a>),
    Owned(OwnedHandle),
}

impl AsHandle for DirHandle<'_> {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        match self {
            Self::Borrowed(handle) => *handle,
            Self::Owned(handle) => handle.as_handle(),
        }
    }
}

pub(crate) struct Walk<'a> {
    start: BorrowedHandle<'a>,
    resolve: Resolve,
    check_dirs: Option<&'a (dyn Check + Sync)>,
    /// Under [`Scope::Unrestricted`], the directory the walk went to by an
    /// absolute path or by `..` above where it was.
    base: Option<OwnedHandle>,
    /// The directories entered from `base` (or `start`), innermost last.
    stack: Vec<OwnedHandle>,
    /// The components still to walk, the next one last.
    todo: Vec<Vec<u8>>,
    links: u32,
    device: Option<u64>,
}

impl<'a> Walk<'a> {
    pub(crate) fn new(
        start: BorrowedHandle<'a>,
        resolve: Resolve,
        check_dirs: Option<&'a (dyn Check + Sync)>,
    ) -> Self {
        Self {
            start,
            resolve,
            check_dirs,
            base: None,
            stack: Vec::new(),
            todo: Vec::new(),
            links: 0,
            device: None,
        }
    }

    fn current(&self) -> BorrowedHandle<'_> {
        match (self.stack.last(), &self.base) {
            (Some(dir), _) | (None, Some(dir)) => dir.as_handle(),
            (None, None) => self.start,
        }
    }

    /// Walks `path`, and calls `last` on the directory its last component
    /// is in and that component (`.` when the path ends with a directory),
    /// with whether a link there is to be followed. What `last` returns
    /// ends the walk, or names a link to follow.
    pub(crate) fn run<T>(
        mut self,
        path: &[u8],
        mut last: impl FnMut(BorrowedHandle<'_>, &[u8], Symlinks) -> Result<Last<T>>,
    ) -> Result<T> {
        if path.is_empty() {
            return Err(ErrorKind::NotFound.into());
        }
        if self.resolve.same_mount {
            self.device = Some(sys::metadata(self.start)?.device());
        }
        if let Some(check) = self.check_dirs {
            check.check(&sys::metadata(self.start)?)?;
        }
        self.push(path)?;
        loop {
            let Some(component) = self.todo.pop() else {
                // The path ended with `.`, `..` or a separator.
                match last(self.current(), b".", self.resolve.symlinks)? {
                    Last::Done(value) => return Ok(value),
                    Last::Link(_) => unreachable!("`.` is never a link"),
                };
            };
            match &component[..] {
                b"" | b"." => {}
                b".." => self.parent()?,
                name if self.todo.is_empty() => {
                    match last(self.current(), name, self.resolve.symlinks)? {
                        Last::Done(value) => return Ok(value),
                        Last::Link(target) => self.follow(&target, true)?,
                    }
                }
                name => match sys::open_step(self.current(), name) {
                    Ok(dir) => self.enter(dir)?,
                    Err(error) => {
                        let target = link_target(self.current(), name, error)?;
                        self.follow(&target, false)?;
                    }
                },
            }
        }
    }

    /// Puts the components of `path` before those left to walk.
    fn push(&mut self, path: &[u8]) -> Result<()> {
        let relative = match sys::split_root(path) {
            None => path,
            Some((root, rest)) => {
                match self.resolve.scope {
                    Scope::Beneath => return Err(ErrorKind::CrossesDevices.into()),
                    Scope::InRoot if root.len() == 1 => self.base = None,
                    // A root other than `/` (a drive): no way to map it
                    // under the starting directory.
                    Scope::InRoot => return Err(ErrorKind::CrossesDevices.into()),
                    Scope::Unrestricted if root.is_empty() => {
                        return Err(ErrorKind::Unsupported.into());
                    }
                    Scope::Unrestricted => {
                        let base = sys::open_root(root)?;
                        self.check_mount(&base)?;
                        self.base = Some(base);
                    }
                }
                self.stack.clear();
                rest
            }
        };
        self.todo.extend(
            relative
                .split(|&c| sys::is_separator(c))
                .rev()
                .map(<[u8]>::to_vec),
        );
        Ok(())
    }

    /// Follows a link whose target is `target`; `last` if it was the last
    /// component.
    fn follow(&mut self, target: &[u8], last: bool) -> Result<()> {
        let allowed = match self.resolve.symlinks {
            Symlinks::Follow => true,
            Symlinks::NoFollowLast => !last,
            Symlinks::Deny => false,
        };
        self.links += 1;
        if !allowed || self.links > MAX_LINKS {
            return Err(ErrorKind::FilesystemLoop.into());
        }
        if target.is_empty() {
            return Err(ErrorKind::NotFound.into());
        }
        self.push(target)
    }

    /// Goes to the parent directory.
    fn parent(&mut self) -> Result<()> {
        match self.resolve.scope {
            Scope::Unrestricted => {
                let parent = match sys::open_parent(self.current()) {
                    Ok(parent) => parent,
                    // No `..` to open on this system: take it from the
                    // way the walk came, as Windows itself does.
                    Err(error) if error.kind() == ErrorKind::Unsupported => {
                        return match self.stack.pop() {
                            Some(_) => Ok(()),
                            None => Err(error.into()),
                        };
                    }
                    Err(error) => return Err(error.into()),
                };
                self.check_dir(&parent)?;
                self.stack.clear();
                self.base = Some(parent);
            }
            Scope::Beneath => {
                if self.stack.pop().is_none() {
                    return Err(ErrorKind::CrossesDevices.into());
                }
            }
            Scope::InRoot => {
                self.stack.pop();
            }
        }
        Ok(())
    }

    /// Goes into `dir`, just opened.
    fn enter(&mut self, dir: OwnedHandle) -> Result<()> {
        self.check_dir(&dir)?;
        self.stack.push(dir);
        Ok(())
    }

    fn check_dir(&self, dir: &OwnedHandle) -> Result<()> {
        if self.device.is_none() && self.check_dirs.is_none() {
            return Ok(());
        }
        let metadata = sys::metadata(dir.as_handle())?;
        self.check_device(&metadata)?;
        if let Some(check) = self.check_dirs {
            check.check(&metadata)?;
        }
        Ok(())
    }

    fn check_mount(&self, handle: &OwnedHandle) -> Result<()> {
        if self.device.is_some() {
            self.check_device(&sys::metadata(handle.as_handle())?)?;
        }
        Ok(())
    }

    /// Refuses what is on another filesystem than the start, under
    /// [`Resolve::same_mount`].
    pub(crate) fn check_device(&self, metadata: &Metadata) -> Result<()> {
        match self.device {
            Some(device) if device != metadata.device() => {
                Err(Error::from(ErrorKind::CrossesDevices))
            }
            _ => Ok(()),
        }
    }
}
