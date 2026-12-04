//! The `brx` binary: parse arguments, run, and map the result to an exit code.

use std::error::Error as _;
use std::io::{self, ErrorKind, Write};
use std::process::ExitCode;

use brx::{Args, Error};
use clap::Parser;

fn main() -> ExitCode {
    let args = Args::parse();
    match brx::run(&args, &mut io::stdout().lock(), &mut io::stderr()) {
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
            ExitCode::FAILURE
        }
    }
}
