//! `brx`: print the programming language breakdown of a directory.
//!
//! The crate exists to back the `brx` binary, so its public surface is only
//! what the binary needs: [`run`], its [`Args`] and [`Format`], and its
//! [`Error`].

mod activity;
mod cli;
mod error;
mod language;
mod report;
mod scan;

use std::fs;
use std::io::Write;

pub use crate::cli::{Args, Format};
pub use crate::error::Error;
use crate::report::Report;

/// Scan the directory named in `args` and write its breakdown to `out`,
/// as text trimmed to lines `width` characters wide when that is known.
/// Problems that leave the scan incomplete are reported to `warn`.
pub fn run(
    args: &Args,
    width: Option<usize>,
    out: &mut impl Write,
    warn: &mut impl Write,
) -> Result<(), Error> {
    if !args.path.is_dir() {
        return Err(Error::NotADirectory(args.path.clone()));
    }
    // The walk reports an unreadable directory as a warning. That suits a
    // subdirectory, but for the root it would leave an empty report.
    if let Err(source) = fs::read_dir(&args.path) {
        return Err(Error::Unreadable {
            path: args.path.clone(),
            source,
        });
    }

    let scan = scan::scan(&args.path);
    for warning in &scan.warnings {
        // Best effort: failing to warn must not cost the user the breakdown.
        let _ = writeln!(warn, "brx: warning: {warning}");
    }

    let mut report = Report::new(&scan, args.long);
    // Activity is a detail, so git is only asked when details are wanted.
    if let Some(summary) = &mut report.detail {
        summary.activity = activity::recent(&args.path);
    }
    let written = match args.format {
        Format::Json => report::write_json(&report, out),
        Format::Text => report::write_text(&report, width, out),
    };
    written.and_then(|()| out.flush()).map_err(Error::Output)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::Path;

    use tempfile::TempDir;

    use super::*;

    /// A writer that fails every time, like a closed or full stream.
    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("broken"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("broken"))
        }
    }

    /// A directory holding one Rust file and an ignore rule that cannot be
    /// parsed, so that scanning it yields both a breakdown and a warning.
    fn dir_with_a_warning() -> TempDir {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "[z-a]\n").unwrap();
        dir
    }

    fn args(path: &Path) -> Args {
        Args {
            path: path.to_path_buf(),
            long: false,
            format: Format::Text,
        }
    }

    #[test]
    fn writes_the_breakdown_to_out_and_warnings_to_warn() {
        let dir = dir_with_a_warning();
        let (mut out, mut warn) = (Vec::new(), Vec::new());
        run(&args(dir.path()), None, &mut out, &mut warn).unwrap();

        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with("Rust  100.0%  █"), "{out}");
        let warn = String::from_utf8(warn).unwrap();
        assert!(warn.starts_with("brx: warning: "), "{warn}");
        assert!(warn.contains(".gitignore"), "{warn}");
        assert_eq!(warn.lines().count(), 1, "{warn}");
    }

    #[test]
    fn a_failed_warning_does_not_stop_the_breakdown() {
        let dir = dir_with_a_warning();
        let mut out = Vec::new();
        run(&args(dir.path()), None, &mut out, &mut Broken).unwrap();
        assert!(!out.is_empty());
    }

    #[test]
    fn a_failed_write_to_out_is_an_output_error() {
        let dir = dir_with_a_warning();
        let result = run(&args(dir.path()), None, &mut Broken, &mut Vec::new());
        assert!(matches!(result, Err(Error::Output(_))), "{result:?}");
    }
}
