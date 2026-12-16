//! Command-line arguments.

use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use serde::Serialize;

/// Print the programming language breakdown of a directory.
///
/// Rust callers can build one with `Args { path, ..Args::default() }`,
/// which keeps compiling as options are added.
#[derive(Debug, Clone, Parser)]
// The doc comment's second paragraph is for rustdoc, not for `--help`.
#[command(name = "brx", version, about, long_about = None)]
pub struct Args {
    /// Directory to scan, or with --repos the one that holds the
    /// repositories.
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Add the details: each row's files and lines (bytes with --unit bytes)
    /// in text; everything known, with totals, in JSON.
    #[arg(short, long)]
    pub long: bool,

    /// How to print the breakdown.
    #[arg(short, long, value_enum, default_value_t = Format::Text)]
    pub format: Format,

    /// What to measure shares in.
    #[arg(long, value_enum, default_value_t = Unit::Lines)]
    pub unit: Unit,

    /// Break the totals down by something other than language.
    #[arg(long, value_enum, value_name = "GROUP")]
    pub group_by: Option<GroupBy>,

    /// Break the totals down by directory, each group reaching N levels
    /// below PATH: 1 with --group-by directory alone.
    #[arg(long, value_name = "N", value_parser = depth)]
    pub depth: Option<usize>,

    /// Summarize each git working tree in PATH, at any depth, instead.
    #[arg(long, conflicts_with_all = ["group_by", "depth", "projects", "git", "activity"])]
    pub repos: bool,

    /// How to order the repositories of --repos.
    #[arg(long, value_enum, value_name = "ORDER", default_value_t = Sort::Path, requires = "repos")]
    pub sort: Sort,

    /// List only the repositories of --repos whose last commit is on or
    /// after DAY, a UTC day written YYYY-MM-DD.
    #[arg(long, value_name = "DAY", value_parser = day, requires = "repos")]
    pub since: Option<String>,

    /// Show what changed since the commit REF names, such as a tag, a
    /// branch or HEAD~10, instead; repeat it for the totals at each commit.
    #[arg(long, value_name = "REF", conflicts_with_all = ["repos", "projects", "git", "activity"])]
    pub compare: Vec<String>,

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

    /// Add the projects found from their manifests, such as Cargo.toml or
    /// package.json.
    #[arg(long)]
    pub projects: bool,

    /// Add what git says about the repository: branch, commits,
    /// contributors and changes since the last commit.
    #[arg(long)]
    pub git: bool,

    /// Add recent git activity: the commits of the last days or weeks.
    #[arg(long)]
    pub activity: bool,

    /// Exit with status 3, after printing, if any warning was printed.
    #[arg(long)]
    pub strict: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            path: PathBuf::from("."),
            long: false,
            format: Format::Text,
            unit: Unit::Lines,
            group_by: None,
            depth: None,
            repos: false,
            sort: Sort::Path,
            since: None,
            compare: Vec::new(),
            hidden: false,
            no_ignore: false,
            include: Vec::new(),
            exclude: Vec::new(),
            language: Vec::new(),
            all_languages: false,
            projects: false,
            git: false,
            activity: false,
            strict: false,
        }
    }
}

/// The ways the breakdown can be printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// Each share, with a bar, one per line.
    Text,
    /// JSON that names its schema version, report and unit.
    Json,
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
    /// The directories under PATH, one level deep unless --depth says
    /// otherwise.
    Directory,
}

/// The orders a repository overview can list its repositories in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Sort {
    /// By path.
    #[default]
    Path,
    /// By total, largest first.
    Total,
    /// By the day of the last commit, latest first.
    LastCommit,
}

/// Parse a `--depth`, which must be at least 1.
fn depth(value: &str) -> Result<usize, String> {
    match value.parse() {
        Ok(0) => Err(String::from("must be at least 1")),
        Ok(depth) => Ok(depth),
        Err(_) => Err(String::from("must be a whole number")),
    }
}

/// Parse a `--since`, which must be a day of the calendar written
/// `YYYY-MM-DD`.
fn day(value: &str) -> Result<String, String> {
    let invalid = || String::from("must be a day written YYYY-MM-DD");
    let parts: Vec<&str> = value.split('-').collect();
    let [year, month, day] = parts[..] else {
        return Err(invalid());
    };
    // Only digits, so that `+1` or ` 1` do not pass for a number.
    let digits = |part: &str, len: usize| {
        let digits = part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
        if digits {
            part.parse::<u32>().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (digits(year, 4), digits(month, 2), digits(day, 2))
    else {
        return Err(invalid());
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return Err(invalid()),
    };
    if (1..=days).contains(&day) {
        Ok(value.to_owned())
    } else {
        Err(invalid())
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
    fn help_leaves_out_what_is_for_rust_callers() {
        let mut command = Args::command();
        for help in [command.render_help(), command.render_long_help()] {
            let help = help.to_string();
            assert!(help.starts_with("Print the programming language"), "{help}");
            assert!(!help.contains("Args"), "{help}");
        }
    }

    #[test]
    fn the_default_matches_a_bare_command_line() {
        let parsed = Args::parse_from(["brx"]);
        assert_eq!(format!("{parsed:?}"), format!("{:?}", Args::default()));
    }

    #[test]
    fn since_is_a_day_of_the_calendar() {
        for valid in ["2026-12-08", "2024-02-29", "2000-02-29", "1970-01-01"] {
            assert_eq!(day(valid), Ok(valid.to_owned()));
        }
        for invalid in [
            "2026-12-8",
            "26-12-08",
            "2026-13-01",
            "2026-00-10",
            "2026-11-31",
            "2026-02-29",
            "1900-02-29",
            "2026-12-08T00:00",
            "2026/12/08",
            "+026-12-08",
            "",
        ] {
            assert!(day(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn depth_is_a_positive_whole_number() {
        assert_eq!(depth("3"), Ok(3));
        assert!(depth("0").is_err());
        assert!(depth("-1").is_err());
        assert!(depth("x").is_err());
    }
}
