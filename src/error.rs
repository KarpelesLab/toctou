//! The error type: a system error, or a check that refused what was opened.

use core::fmt;

use oscall::ErrorKind;

/// The result of the operations of this crate.
pub type Result<T> = core::result::Result<T, Error>;

/// Why an operation failed.
///
/// Either the system refused it ([`Error::Os`]), or it succeeded and a
/// [`Check`](crate::Check) refused what it opened ([`Error::Check`]). In the
/// second case the handle is closed before the error is returned: nothing
/// that failed a check escapes.
///
/// A lookup that would leave the directory it started from fails with
/// [`ErrorKind::CrossesDevices`] (`EXDEV`, as `openat2` reports it), and
/// one that meets a symbolic link it may not follow with
/// [`ErrorKind::FilesystemLoop`] (`ELOOP`).
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The system's own error.
    Os(oscall::Error),
    /// A check refused what was opened.
    Check(CheckFailure),
}

impl Error {
    /// The portable classification of the error. A failed check is
    /// [`ErrorKind::PermissionDenied`].
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Os(error) => error.kind(),
            Self::Check(_) => ErrorKind::PermissionDenied,
        }
    }

    /// The system's error, if that is what this is.
    pub const fn os_error(&self) -> Option<oscall::Error> {
        match self {
            Self::Os(error) => Some(*error),
            Self::Check(_) => None,
        }
    }

    /// The failed check, if that is what this is.
    pub const fn check_failure(&self) -> Option<&CheckFailure> {
        match self {
            Self::Os(_) => None,
            Self::Check(failure) => Some(failure),
        }
    }
}

impl From<oscall::Error> for Error {
    #[inline]
    fn from(error: oscall::Error) -> Self {
        Self::Os(error)
    }
}

impl From<ErrorKind> for Error {
    #[inline]
    fn from(kind: ErrorKind) -> Self {
        Self::Os(kind.into())
    }
}

impl From<CheckFailure> for Error {
    #[inline]
    fn from(failure: CheckFailure) -> Self {
        Self::Check(failure)
    }
}

impl PartialEq<ErrorKind> for Error {
    fn eq(&self, kind: &ErrorKind) -> bool {
        self.kind() == *kind
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os(error) => fmt::Debug::fmt(error, f),
            Self::Check(failure) => fmt::Debug::fmt(failure, f),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os(error) => fmt::Display::fmt(error, f),
            Self::Check(failure) => fmt::Display::fmt(failure, f),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Os(error) => Some(error),
            Self::Check(failure) => Some(failure),
        }
    }
}

#[cfg(feature = "std")]
impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::Os(error) => error.into(),
            Error::Check(failure) => Self::new(std::io::ErrorKind::PermissionDenied, failure),
        }
    }
}

/// What a [`Check`](crate::Check) reports when it refuses a file: a short,
/// static description of what was wrong.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CheckFailure {
    reason: &'static str,
}

impl CheckFailure {
    /// A failure, described by `reason` ("not owned by the expected user").
    #[inline]
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    /// What was wrong.
    #[inline]
    pub const fn reason(&self) -> &'static str {
        self.reason
    }
}

impl fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "check failed: {}", self.reason)
    }
}

impl core::error::Error for CheckFailure {}
