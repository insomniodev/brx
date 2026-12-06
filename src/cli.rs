//! Command-line arguments.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};

/// Print the programming language breakdown of a directory.
#[derive(Debug, Parser)]
#[command(name = "brx", version, about)]
pub struct Args {
    /// Directory to scan.
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Add the details: each language's files and lines, and recent git
    /// activity, in text; everything known, with totals, in JSON.
    #[arg(short, long)]
    pub long: bool,

    /// How to print the breakdown.
    #[arg(short, long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
}

/// The ways the breakdown can be printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Each language's share, with a bar, one per line.
    Text,
    /// Each language's name and share as JSON, with every detail under `-l`.
    Json,
}
