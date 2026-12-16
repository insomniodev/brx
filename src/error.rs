//! Errors that stop `brx` from producing a breakdown, or from succeeding.

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::git::Problem;

/// A failure that stops a run, or under `--strict` fails it.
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
    /// An `--include` or `--exclude` glob could not be parsed.
    Glob {
        /// The glob as given.
        glob: String,
        /// Why it could not be parsed.
        source: ignore::Error,
    },
    /// A `--language` names no language `brx` knows.
    UnknownLanguage(String),
    /// The commit to compare with could not be read.
    Compare {
        /// What was given to name the commit.
        reference: String,
        /// Why git could not read it.
        problem: Problem,
    },
    /// Writing the breakdown failed.
    Output(io::Error),
    /// The breakdown was written, but under `--strict`, and something could
    /// not be read: this many warnings were printed.
    Incomplete(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotADirectory(path) => write!(f, "{} is not a directory", path.display()),
            Error::Unreadable { path, .. } => write!(f, "could not read {}", path.display()),
            Error::Glob { glob, .. } => write!(f, "invalid glob {glob}"),
            Error::UnknownLanguage(name) => write!(f, "unknown language {name}"),
            Error::Compare { reference, .. } => write!(f, "could not compare with {reference}"),
            Error::Output(_) => write!(f, "could not write output"),
            Error::Incomplete(1) => write!(f, "incomplete scan: 1 warning"),
            Error::Incomplete(warnings) => write!(f, "incomplete scan: {warnings} warnings"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::NotADirectory(_) | Error::UnknownLanguage(_) | Error::Incomplete(_) => None,
            Error::Unreadable { source, .. } | Error::Output(source) => Some(source),
            Error::Glob { source, .. } => Some(source),
            Error::Compare { problem, .. } => Some(problem),
        }
    }
}
