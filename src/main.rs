//! The `brx` binary: parse arguments, measure the terminal, run, and map
//! the result to an exit code.

use std::error::Error as _;
use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use brx::{Args, Error};
use clap::Parser;
use terminal_size::{Width, terminal_size_of};

/// The exit status of a `--strict` run that wrote its report and printed
/// warnings: neither a failure, 1, nor invalid options, 2.
const INCOMPLETE: u8 = 3;

fn main() -> ExitCode {
    let args = Args::parse();
    // Only stdout's own terminal counts: piped output is not trimmed.
    let width = terminal_size_of(io::stdout()).map(|(Width(columns), _)| usize::from(columns));
    match brx::run(&args, width, &mut io::stdout().lock(), &mut io::stderr()) {
        Ok(()) => ExitCode::SUCCESS,
        // A closed pipe, as in `brx | head`, is not a failure.
        Err(Error::Output(error)) if error.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            let mut message = format!("brx: {error}");
            if let Some(cause) = error.source() {
                message.push_str(&format!(": {cause}"));
            }
            // Best effort: `eprintln!` would panic if stderr itself is broken.
            let _ = writeln!(io::stderr(), "{message}");
            match error {
                // The report was written in full, which a caller can tell
                // from a run that failed to produce one.
                Error::Incomplete(_) => ExitCode::from(INCOMPLETE),
                _ => ExitCode::FAILURE,
            }
        }
    }
}
