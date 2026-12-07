//! Command-line arguments.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use serde::Serialize;

/// Print the programming language breakdown of a directory.
///
/// Rust callers can build one with `Args { path, ..Args::default() }`,
/// which keeps compiling as options are added.
#[derive(Debug, Clone, Parser)]
#[command(name = "brx", version, about)]
pub struct Args {
    /// Directory to scan.
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Add the details: each row's files and lines (bytes with --by bytes),
    /// and recent git activity, in text; everything known, with totals, in
    /// JSON.
    #[arg(short, long)]
    pub long: bool,

    /// How to print the breakdown.
    #[arg(short, long, value_enum, default_value_t = Format::Text)]
    pub format: Format,

    /// What to measure shares in.
    #[arg(long, value_enum, default_value_t = Unit::Lines)]
    pub by: Unit,

    /// Break the totals down by something other than language.
    #[arg(long, value_enum, value_name = "GROUP")]
    pub group_by: Option<GroupBy>,

    /// How many directory levels below PATH a group reaches.
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = depth, requires = "group_by")]
    pub depth: usize,

    /// Summarize each git working tree directly inside this directory.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["path", "group_by"])]
    pub repos: Option<PathBuf>,

    /// Also scan hidden files and directories.
    #[arg(long)]
    pub hidden: bool,

    /// Ignore .gitignore, .ignore and git exclude rules.
    #[arg(long)]
    pub no_ignore: bool,

    /// Count only files matching this glob, such as '*.rs' or 'src/**';
    /// repeatable.
    #[arg(long, value_name = "GLOB")]
    pub include: Vec<String>,

    /// Skip files and directories matching this glob; repeatable, and wins
    /// over --include.
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Count only this language, whatever its kind; repeatable.
    #[arg(long, value_name = "NAME", value_parser = language)]
    pub language: Vec<String>,

    /// Count data and prose languages, such as JSON and Markdown, too.
    #[arg(long)]
    pub all_languages: bool,

    /// Exit with status 1, after printing, if any warning was printed.
    #[arg(long)]
    pub strict: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            path: PathBuf::from("."),
            long: false,
            format: Format::Text,
            by: Unit::Lines,
            group_by: None,
            depth: 1,
            repos: None,
            hidden: false,
            no_ignore: false,
            include: Vec::new(),
            exclude: Vec::new(),
            language: Vec::new(),
            all_languages: false,
            strict: false,
        }
    }
}

/// The ways the breakdown can be printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Each share, with a bar, one per line.
    Text,
    /// JSON in the shape of brx 0.1 for the reports it had, and in the
    /// versioned shape otherwise.
    Json,
    /// Versioned JSON, which names its schema, report and unit.
    #[value(name = "json-v1")]
    JsonV1,
}

/// What a share is a share of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    /// Physical lines, blank lines and comments included.
    #[default]
    Lines,
    /// Bytes on disk.
    Bytes,
    /// Files.
    Files,
}

/// What a report can break the totals down by, besides language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum GroupBy {
    /// The directories under PATH, down to --depth levels.
    Directory,
}

/// Parse a `--depth`, which must be at least 1.
fn depth(value: &str) -> Result<usize, String> {
    match value.parse() {
        Ok(0) => Err(String::from("must be at least 1")),
        Ok(depth) => Ok(depth),
        Err(_) => Err(String::from("must be a whole number")),
    }
}

/// Parse a `--language`, which must name a language `brx` knows.
fn language(value: &str) -> Result<String, String> {
    match crate::language::named(value) {
        Some(language) => Ok(language.name.to_owned()),
        None => Err(String::from("not a language brx knows")),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_definition_is_consistent() {
        Args::command().debug_assert();
    }

    #[test]
    fn the_default_matches_a_bare_command_line() {
        let parsed = Args::parse_from(["brx"]);
        assert_eq!(format!("{parsed:?}"), format!("{:?}", Args::default()));
    }

    #[test]
    fn depth_is_a_positive_whole_number() {
        assert_eq!(depth("3"), Ok(3));
        assert!(depth("0").is_err());
        assert!(depth("-1").is_err());
        assert!(depth("x").is_err());
    }
}
