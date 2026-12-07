//! `brx`: print the programming language breakdown of a directory.
//!
//! The crate backs the `brx` binary: [`run`] does what the binary does, with
//! its [`Args`]. [`analyze`] is the measurement underneath, for Rust callers
//! that want the totals of a directory rather than a printed report, and
//! [`projects`], [`git_summary`] and [`git_activity`] inspect it further.

mod classify;
mod cli;
mod error;
mod git;
mod language;
mod project;
mod report;
mod scan;
mod workspace;

use std::fs;
use std::io::Write;
use std::path::Path;

pub use crate::cli::{Args, Format, GroupBy, Unit};
pub use crate::error::Error;
pub use crate::git::{Activity, Changes, GitSummary, Problem as GitProblem};
pub use crate::language::{Kind, Language};
pub use crate::project::{Ecosystem, Fact, Project};
use crate::report::{ProjectRow, Report, RepositoryRow, Selection, Workspace};
pub use crate::scan::{Count, Scan, ScanOptions, Skipped, Stats, Warning, WarningKind};

/// Scan the directory `root` as `options` say and return its totals by
/// group and language, with the problems that left anything out. Fails only
/// when `root` is not a readable directory or a glob does not parse.
pub fn analyze(root: &Path, options: &ScanOptions) -> Result<Scan, Error> {
    if !root.is_dir() {
        return Err(Error::NotADirectory(root.to_path_buf()));
    }
    // The walk reports an unreadable directory as a warning. That suits a
    // subdirectory, but for the root it would leave an empty report.
    if let Err(source) = fs::read_dir(root) {
        return Err(Error::Unreadable {
            path: root.to_path_buf(),
            source,
        });
    }
    scan::scan(root, options)
}

/// The projects that the files `scan` chose under `root` show, found from
/// their manifests and never by running anything, sorted by path.
pub fn projects(root: &Path, scan: &Scan) -> Vec<Project> {
    project::detect(root, &scan.project_files)
}

/// Ask git what it knows about the working tree around `dir`: the branch,
/// and the commits, contributors and changes under `dir`.
pub fn git_summary(dir: &Path) -> Result<GitSummary, GitProblem> {
    git::summary(dir)
}

/// Ask git for the commits that changed anything under `dir` in each of the
/// last days and weeks.
pub fn git_activity(dir: &Path) -> Result<Activity, GitProblem> {
    git::recent(dir)
}

/// Do what `args` ask: scan the directory, or each repository of the
/// workspace, they name and write the report to `out`, as text trimmed to
/// lines `width` characters wide when that is known. Problems that leave
/// the scan incomplete are reported to `warn`, and under `--strict` fail
/// the run once the report is written.
pub fn run(
    args: &Args,
    width: Option<usize>,
    out: &mut impl Write,
    warn: &mut impl Write,
) -> Result<(), Error> {
    let selection = selection(args)?;
    let options = ScanOptions {
        hidden: args.hidden,
        no_ignore: args.no_ignore,
        include: args.include.clone(),
        exclude: args.exclude.clone(),
        depth: group_depth(args),
    };
    // A workspace may hold no repository to scan, and so to parse them.
    scan::check_globs(&options)?;
    let warnings = if args.repos {
        run_workspace(args, &options, &selection, width, out, warn)?
    } else {
        run_scan(args, &options, &selection, width, out, warn)?
    };
    if args.strict && warnings > 0 {
        return Err(Error::Incomplete(warnings));
    }
    Ok(())
}

/// How many levels deep `args` group by directory, if they do: `--depth`
/// asks for directories on its own, and they are one level deep without it.
fn group_depth(args: &Args) -> Option<usize> {
    match (args.group_by, args.depth) {
        (None, None) => None,
        (Some(GroupBy::Directory) | None, depth) => Some(depth.unwrap_or(1)),
    }
}

/// What `args` choose to cover and measure.
fn selection(args: &Args) -> Result<Selection, Error> {
    let languages = args
        .language
        .iter()
        .map(|name| language::named(name).ok_or_else(|| Error::UnknownLanguage(name.clone())));
    Ok(Selection {
        unit: args.unit,
        languages: languages.collect::<Result<_, _>>()?,
        all_languages: args.all_languages,
    })
}

/// Scan the directory `args` name and write its breakdown, with the
/// sections they ask for, returning how many warnings were printed.
fn run_scan(
    args: &Args,
    options: &ScanOptions,
    selection: &Selection,
    width: Option<usize>,
    out: &mut impl Write,
    warn: &mut impl Write,
) -> Result<usize, Error> {
    let mut scan = analyze(&args.path, options)?;
    let (activity, git) = ask_git(args, &mut scan.warnings);
    print_warnings(&scan.warnings, warn);
    let mut report = match options.depth {
        Some(depth) => Report::directories(&scan, selection, depth, args.long),
        None => Report::languages(&scan, selection, args.long),
    };
    report.activity = activity;
    report.git = git;
    if args.projects {
        let projects = projects(&args.path, &scan);
        let rows = projects.iter().map(|p| ProjectRow::new(p, args.long));
        report.projects = Some(rows.collect());
    }
    let written = match args.format {
        Format::Text => report::write_text(&report, width, out),
        Format::Json => report::write_json(&report, out),
    };
    written.and_then(|()| out.flush()).map_err(Error::Output)?;
    Ok(scan.warnings.len())
}

/// Ask git for the activity and the summary of the directory `args` name,
/// as far as they ask for them, adding to `warnings` why git could not
/// answer. Git does not run unless they ask for one of the two.
fn ask_git(args: &Args, warnings: &mut Vec<Warning>) -> (Option<Activity>, Option<GitSummary>) {
    let dir = &args.path;
    let mut problems = Vec::new();
    let activity = if args.activity {
        match git::recent(dir) {
            Ok(activity) => Some(activity),
            // A repository without commits has an answer: none.
            Err(GitProblem::NoCommits) => Some(Activity::without_commits()),
            Err(problem) => {
                problems.push(problem);
                None
            }
        }
    } else {
        None
    };
    let summary = if args.git {
        git::summary(dir)
            .map_err(|problem| problems.push(problem))
            .ok()
    } else {
        None
    };
    // Asking twice, both may fail alike: say so once.
    problems.dedup();
    for problem in problems {
        warnings.push(Warning {
            message: format!("{}: {problem}", dir.display()),
            path: Some(dir.clone()),
            kind: WarningKind::Git,
        });
    }
    warnings.sort();
    (activity, summary)
}

/// Scan each repository of the workspace `args` name, one after another, as
/// each scan is parallel already, and write the overview, returning how
/// many warnings were printed. A repository that cannot be scanned is a
/// warning.
fn run_workspace(
    args: &Args,
    options: &ScanOptions,
    selection: &Selection,
    width: Option<usize>,
    out: &mut impl Write,
    warn: &mut impl Write,
) -> Result<usize, Error> {
    let (paths, mut warnings) = workspace::repositories(&args.path)?;
    let mut repositories = Vec::new();
    for path in paths {
        let scan = match analyze(&path, options) {
            Ok(scan) => scan,
            Err(Error::NotADirectory(_)) => {
                warnings.push(Warning::unreadable(path, &"not a directory"));
                continue;
            }
            Err(Error::Unreadable { source, .. }) => {
                warnings.push(Warning::unreadable(path, &source));
                continue;
            }
            Err(error) => return Err(error),
        };
        warnings.extend(scan.warnings.iter().cloned());
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy().into_owned();
        let last_commit = git::last_commit(&path).ok();
        let row = RepositoryRow::new(name, &scan, last_commit, selection, args.long);
        repositories.push(row);
    }
    warnings.sort();
    print_warnings(&warnings, warn);
    let count = warnings.len();
    let workspace = Workspace {
        unit: selection.unit,
        repositories,
        warnings: args.long.then_some(warnings),
    };
    let written = match args.format {
        Format::Text => report::write_workspace_text(&workspace, width, out),
        Format::Json => report::write_workspace_json(&workspace, out),
    };
    written.and_then(|()| out.flush()).map_err(Error::Output)?;
    Ok(count)
}

/// Report each warning to `warn` on a line of its own.
fn print_warnings(warnings: &[Warning], warn: &mut impl Write) {
    for warning in warnings {
        // Best effort: failing to warn must not cost the user the breakdown.
        let _ = writeln!(warn, "brx: warning: {warning}");
    }
}

#[cfg(test)]
mod tests {
    use std::io;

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
            ..Args::default()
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
    fn strict_fails_after_writing_the_breakdown() {
        let dir = dir_with_a_warning();
        let strict = Args {
            strict: true,
            ..args(dir.path())
        };
        let mut out = Vec::new();
        let result = run(&strict, None, &mut out, &mut Vec::new());
        assert!(matches!(result, Err(Error::Incomplete(1))), "{result:?}");
        assert!(!out.is_empty());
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

    #[test]
    fn an_unknown_language_is_an_error() {
        let dir = dir_with_a_warning();
        let args = Args {
            language: vec![String::from("Klingon")],
            ..args(dir.path())
        };
        let result = run(&args, None, &mut Vec::new(), &mut Vec::new());
        assert!(
            matches!(result, Err(Error::UnknownLanguage(_))),
            "{result:?}"
        );
    }

    #[test]
    fn a_bad_glob_is_an_error() {
        let dir = dir_with_a_warning();
        let options = ScanOptions {
            exclude: vec![String::from("a[")],
            ..ScanOptions::default()
        };
        let result = analyze(dir.path(), &options);
        assert!(matches!(result, Err(Error::Glob { .. })), "{result:?}");
    }
}
