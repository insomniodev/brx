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

    /// Also print files and lines per language.
    #[arg(short, long, conflicts_with = "json")]
    pub long: bool,

    /// Print files, lines, bytes and share per language as JSON.
    #[arg(long)]
    pub json: bool,
}
