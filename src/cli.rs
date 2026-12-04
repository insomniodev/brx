//! Command-line arguments.

use std::path::PathBuf;

use clap::Parser;

/// Print the programming language breakdown of a directory.
#[derive(Debug, Parser)]
#[command(name = "brx", version, about)]
pub struct Args {
    /// Directory to scan.
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Print files, lines, bytes and share per language as JSON.
    #[arg(long)]
    pub json: bool,
}
