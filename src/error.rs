//! Errors that stop `brx` from producing a breakdown.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// A failure that stops a run.
#[derive(Debug)]
pub enum Error {
    /// The path to scan does not exist or is not a directory.
    NotADirectory(PathBuf),
    /// The directory to scan could not be listed.
    Unreadable {
        /// The directory named on the command line.
        path: PathBuf,
        /// Why listing it failed.
        source: io::Error,
    },
    /// Writing the breakdown failed.
    Output(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotADirectory(path) => write!(f, "{} is not a directory", path.display()),
            Error::Unreadable { path, .. } => write!(f, "could not read {}", path.display()),
            Error::Output(_) => write!(f, "could not write output"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::NotADirectory(_) => None,
            Error::Unreadable { source, .. } | Error::Output(source) => Some(source),
        }
    }
}
