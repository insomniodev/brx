//! Asking the `git` program about a directory's history and working tree.
//!
//! Every command runs with the environment isolated, in the C locale so its
//! errors can be told apart, and without optional locks; none of them
//! writes to the repository.

mod activity;
mod summary;
mod tree;

use std::fmt;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub use self::activity::{Activity, recent};
pub use self::summary::{Changes, GitSummary, summary};
pub use self::tree::{Blobs, Reference, files, prefix, resolve};

/// Environment variables that point git at one repository whatever
/// directory it runs in, as `git rev-parse --local-env-vars` lists them.
const REPOSITORY_VARIABLES: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// Why git could not tell what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The `git` program could not be found or started.
    NotInstalled,
    /// The directory is not inside a git working tree.
    NotARepository,
    /// The repository has no commits yet.
    NoCommits,
    /// What was given to name a commit names none in the repository.
    NoSuchCommit,
    /// Git ran and failed.
    Failed {
        /// The git command that failed, such as `git log`.
        command: String,
        /// The first line git wrote to stderr that is not a warning, or
        /// how it exited if none.
        message: String,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NotInstalled => f.write_str("git is not installed"),
            Problem::NotARepository => f.write_str("not in a git repository"),
            Problem::NoCommits => f.write_str("no commits yet"),
            Problem::NoSuchCommit => f.write_str("no such commit"),
            Problem::Failed { command, message } => write!(f, "{command} failed: {message}"),
        }
    }
}

impl std::error::Error for Problem {}

/// What one git command did.
struct Run {
    /// The command, such as `git log`, to name it in a problem.
    command: String,
    /// Its exit code, or `None` when a signal ended it.
    code: Option<i32>,
    /// What it printed, lossily decoded.
    stdout: String,
    /// What it wrote to stderr, lossily decoded.
    stderr: String,
}

impl Run {
    /// Whether the command succeeded.
    fn succeeded(&self) -> bool {
        self.code == Some(0)
    }

    /// Why the command failed, as far as its exit and stderr tell.
    fn problem(&self) -> Problem {
        classify(&self.command, self.code, &self.stderr)
    }

    /// What it printed if it succeeded, or why it failed.
    fn stdout(self) -> Result<String, Problem> {
        if self.succeeded() {
            Ok(self.stdout)
        } else {
            Err(self.problem())
        }
    }
}

/// A git command with `args` on the repository around `dir`, isolated from
/// any repository the environment names, given no input and kept from
/// fetching.
fn command(dir: &Path, args: &[&str]) -> Command {
    let mut git = Command::new("git");
    // Set by a git hook, say, these would have git read the repository they
    // name in place of the one around `dir`.
    for variable in REPOSITORY_VARIABLES {
        git.env_remove(variable);
    }
    // Untranslated messages, so `classify` can read them.
    git.env("LC_ALL", "C")
        // What `--no-optional-locks` sets, which a git older than 2.15
        // ignores rather than rejects: no incidental index refresh.
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Nothing a partial clone lacks is fetched: a git that knows the
        // first never tries, and one that does not is allowed no transport
        // to try with.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", ":")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null());
    git
}

/// Why the git command `command` could not be started.
fn not_started(command: String, error: &io::Error) -> Problem {
    if error.kind() == io::ErrorKind::NotFound {
        return Problem::NotInstalled;
    }
    let message = error.to_string();
    Problem::Failed { command, message }
}

/// Run git with `args` on the repository around `dir`, as `command` sets
/// it up, and return what it did, failing only when git could not be
/// started.
fn git(dir: &Path, args: &[&str]) -> Result<Run, Problem> {
    let command_name = command_name(args);
    let output = match command(dir, args).output() {
        Ok(output) => output,
        Err(error) => return Err(not_started(command_name, &error)),
    };
    let command = command_name;
    Ok(Run {
        command,
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Run git with `args` on the repository around `dir` and return what it
/// printed, or why it could not.
fn run(dir: &Path, args: &[&str]) -> Result<String, Problem> {
    git(dir, args)?.stdout()
}

/// The command `args` run, such as `git log`, past any global options.
fn command_name(args: &[&str]) -> String {
    let name = args.iter().find(|arg| !arg.starts_with('-'));
    format!("git {}", name.unwrap_or(&""))
}

/// Why `command` failed, given its exit `code` and what it wrote to
/// `stderr` in the C locale.
fn classify(command: &str, code: Option<i32>, stderr: &str) -> Problem {
    if stderr.contains("not a git repository") {
        return Problem::NotARepository;
    }
    // The reason, past any warning git gave before it.
    let lines = || {
        stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    let line = lines()
        .find(|line| !line.starts_with("warning: "))
        .or_else(|| lines().next());
    let message = match (line, code) {
        (Some(line), _) => line.to_owned(),
        (None, Some(code)) => format!("exit status {code}"),
        (None, None) => String::from("killed by a signal"),
    };
    Problem::Failed {
        command: command.to_owned(),
        message,
    }
}

/// Check that `dir` is inside a git working tree, after printing anything
/// `extra` asks `git rev-parse` for, whose output is returned.
fn probe(dir: &Path, extra: &[&str]) -> Result<String, Problem> {
    let args = [&["rev-parse", "--is-inside-work-tree"], extra].concat();
    let stdout = run(dir, &args)?;
    // Inside a `.git` directory, git answers "false".
    match stdout.lines().next() {
        Some("true") => Ok(stdout),
        _ => Err(Problem::NotARepository),
    }
}

/// The id of the commit HEAD points at in the repository git finds from
/// `dir` with the global options `options`, or `None` before the first
/// commit.
fn head(dir: &Path, options: &[&str]) -> Result<Option<String>, Problem> {
    revision(dir, options, "HEAD")
}

/// The id of the object `name` names in the repository git finds from
/// `dir` with the global options `options`, or `None` when it names none.
/// A `name` git would take for an option must not get here.
fn revision(dir: &Path, options: &[&str], name: &str) -> Result<Option<String>, Problem> {
    let args = [options, &["rev-parse", "--verify", "--quiet", name]].concat();
    let run = git(dir, &args)?;
    head_from(&run)
}

/// What `git rev-parse --verify --quiet` says of the name it was given:
/// the object it names, or `None` when it exits 1 having said nothing, as
/// it does for HEAD on an unborn branch.
fn head_from(run: &Run) -> Result<Option<String>, Problem> {
    match run.code {
        Some(0) => Ok(run.stdout.lines().next().map(|id| id.trim().to_owned())),
        Some(1) if run.stderr.trim().is_empty() => Ok(None),
        _ => Err(run.problem()),
    }
}

/// The commit times in `stdout`, one a line, skipping anything
/// else, such as signature output that the user's configuration adds.
fn commit_times(stdout: &str) -> impl Iterator<Item = u64> + '_ {
    stdout.lines().filter_map(|line| line.trim().parse().ok())
}

/// The day of the latest commit on the branch checked out in the working
/// tree `dir`, whose `.git` is a directory or a linked worktree's file, as
/// `YYYY-MM-DD` in UTC.
pub fn last_commit(dir: &Path) -> Result<String, Problem> {
    // Naming the git directory keeps git from reading a repository above
    // `dir` when `dir/.git` is not one.
    const GIT_DIR: &[&str] = &["--git-dir=.git"];
    head(dir, GIT_DIR)?.ok_or(Problem::NoCommits)?;
    let args = [GIT_DIR, &["log", "-1", "--format=%ct"]].concat();
    let stdout = run(dir, &args)?;
    let time = commit_times(&stdout)
        .next()
        .ok_or_else(|| Problem::Failed {
            command: String::from("git log"),
            message: String::from("printed no commit time"),
        })?;
    Ok(day(time))
}

/// The UTC day `seconds` after the Unix epoch, as `YYYY-MM-DD`.
fn day(seconds: u64) -> String {
    // Howard Hinnant's `civil_from_days`, for days on or after 1970-01-01.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Building real repositories for the tests of this module and its
/// submodules.
#[cfg(test)]
pub(crate) mod fixture {
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::process::{Command, Output, Stdio};

    use tempfile::TempDir;

    use super::REPOSITORY_VARIABLES;

    /// Run `git` with `args` in `dir`, with an identity to commit as, no
    /// other repository named by the environment, and commits dated `time`
    /// seconds after the epoch.
    pub fn git_at(dir: &Path, args: &[&str], time: u64) -> io::Result<Output> {
        let mut git = Command::new("git");
        for variable in REPOSITORY_VARIABLES {
            git.env_remove(variable);
        }
        let date = format!("@{time} +0000");
        git.current_dir(dir)
            .args(["-c", "user.name=brx", "-c", "user.email=brx@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .stdin(Stdio::null())
            .output()
    }

    /// Run `git` with `args` in `dir` as `git_at` does, failing the test
    /// unless it succeeds, and return what it printed.
    pub fn git(dir: &Path, args: &[&str]) -> String {
        let output = git_at(dir, args, 1_700_000_000).unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {args:?} failed: {stderr}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// A new git repository with nothing committed, holding `files` (path,
    /// contents), or `None` where git is not installed.
    pub fn repository(files: &[(&str, &str)]) -> Option<TempDir> {
        let dir = TempDir::new().unwrap();
        match git_at(dir.path(), &["init"], 0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                eprintln!("skipped: git is not installed");
                return None;
            }
            result => assert!(result.unwrap().status.success()),
        }
        write(dir.path(), files);
        Some(dir)
    }

    /// Write `files` (path, contents) under `dir`.
    pub fn write(dir: &Path, files: &[(&str, &str)]) {
        for (path, contents) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    /// Commit every change under `dir`, dated `time`, as `author`.
    pub fn commit_all_as(dir: &Path, time: u64, author: &str) {
        let author = format!("--author={author}");
        for args in [&["add", "--all"][..], &["commit", "-m", "change", &author]] {
            let output = git_at(dir, args, time).unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "git {args:?} failed: {stderr}");
        }
    }

    /// Commit every change under `dir`, dated `time`.
    pub fn commit_all(dir: &Path, time: u64) {
        commit_all_as(dir, time, "brx <brx@example.com>");
    }

    /// A clone of the repository at `origin` that leaves what `filter`
    /// names to be fetched when it is needed, as `git clone --filter` does.
    #[cfg(unix)]
    pub fn partial_clone(origin: &Path, filter: &str) -> TempDir {
        for setting in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            git(origin, &["config", setting, "true"]);
        }
        let clone = TempDir::new().unwrap();
        let filter = format!("--filter={filter}");
        // `--no-local` clones through the transport, which honors the filter.
        let clone_from = ["clone", "--quiet", "--no-local", &filter];
        let paths = [origin.to_str().unwrap(), "."];
        git(clone.path(), &[&clone_from[..], &paths].concat());
        clone
    }

    /// How many objects the repository around `dir` holds, as `git
    /// count-objects -v` tells it.
    #[cfg(unix)]
    pub fn objects(dir: &Path) -> String {
        git(dir, &["count-objects", "-v"])
    }

    /// A fresh directory in no git repository, or `None` when the system's
    /// temporary directory sits inside one.
    pub fn outside_any_repository() -> Option<TempDir> {
        let dir = TempDir::new().unwrap();
        let output = git_at(dir.path(), &["rev-parse", "--git-dir"], 0).ok()?;
        if output.status.success() {
            eprintln!("skipped: the temporary directory is inside a repository");
            return None;
        }
        Some(dir)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn days_are_utc_calendar_dates() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(86_399), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_709_164_800), "2024-02-29");
        assert_eq!(day(1_798_761_599), "2026-12-31");
        assert_eq!(day(1_798_761_600), "2027-01-01");
    }

    #[cfg(unix)]
    #[test]
    fn nothing_a_partial_clone_lacks_is_fetched() {
        let Some(origin) = fixture::repository(&[("a.rs", "1\n"), ("sub/b.rs", "1\n")]) else {
            return;
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        fixture::commit_all(origin.path(), now.as_secs() - 120);
        fixture::write(origin.path(), &[("a.rs", "2\n")]);
        fixture::commit_all(origin.path(), now.as_secs() - 60);
        // It holds the directories of the commit checked out and no other,
        // so what changed in each commit cannot be told without them.
        let clone = fixture::partial_clone(origin.path(), "tree:0");
        let held = fixture::objects(clone.path());
        let failed = |problem| matches!(problem, Problem::Failed { .. });
        assert!(summary(clone.path()).is_err_and(failed));
        assert!(recent(clone.path()).is_err_and(failed));
        let first = resolve(clone.path(), "HEAD~1").unwrap();
        assert!(files(clone.path(), &first.commit).is_err_and(failed));
        assert_eq!(fixture::objects(clone.path()), held);
        // Left to itself, git fetches them to answer.
        fixture::git(clone.path(), &["log", "-1", "--format=%ct", "--", "."]);
        assert_ne!(fixture::objects(clone.path()), held);
    }

    #[test]
    fn problems_are_told_apart_by_stderr() {
        let not_a_repository =
            "fatal: not a git repository (or any of the parent directories): .git\n";
        assert_eq!(
            classify("git rev-parse", Some(128), not_a_repository),
            Problem::NotARepository
        );
        let dubious = "\nfatal: detected dubious ownership in repository at '/x'\nhint\n";
        assert_eq!(
            classify("git log", Some(128), dubious),
            Problem::Failed {
                command: String::from("git log"),
                message: String::from("fatal: detected dubious ownership in repository at '/x'"),
            }
        );
        // A warning that comes first is not why git failed.
        let warned = "warning: lazy fetching disabled\nfatal: could not fetch\n";
        assert_eq!(
            classify("git ls-tree", Some(128), warned),
            Problem::Failed {
                command: String::from("git ls-tree"),
                message: String::from("fatal: could not fetch"),
            }
        );
        let failed = |code| match classify("git log", code, " \n") {
            Problem::Failed { message, .. } => message,
            problem => panic!("{problem:?}"),
        };
        assert_eq!(failed(Some(3)), "exit status 3");
        let only_warned = classify("git log", Some(1), "warning: odd\n");
        assert!(
            matches!(only_warned, Problem::Failed { message, .. } if message == "warning: odd")
        );
        assert_eq!(failed(None), "killed by a signal");
    }

    #[test]
    fn head_is_missing_only_when_rev_parse_says_nothing() {
        let run = |code, stdout: &str, stderr: &str| Run {
            command: String::from("git rev-parse"),
            code,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        };
        assert_eq!(
            head_from(&run(Some(0), "abc123\n", "")),
            Ok(Some(String::from("abc123")))
        );
        assert_eq!(head_from(&run(Some(1), "", "")), Ok(None));
        assert!(matches!(
            head_from(&run(Some(1), "", "error: broken\n")),
            Err(Problem::Failed { .. })
        ));
        assert_eq!(
            head_from(&run(Some(128), "", "fatal: not a git repository: '.git'\n")),
            Err(Problem::NotARepository)
        );
    }

    #[test]
    fn commands_are_named_past_global_options() {
        assert_eq!(command_name(&["--git-dir=.git", "log", "-1"]), "git log");
        assert_eq!(command_name(&["shortlog", "-s"]), "git shortlog");
    }

    #[test]
    fn problems_read_as_sentences() {
        assert_eq!(Problem::NotInstalled.to_string(), "git is not installed");
        assert_eq!(
            Problem::NotARepository.to_string(),
            "not in a git repository"
        );
        assert_eq!(Problem::NoCommits.to_string(), "no commits yet");
        assert_eq!(Problem::NoSuchCommit.to_string(), "no such commit");
        let failed = Problem::Failed {
            command: String::from("git log"),
            message: String::from("fatal: bad"),
        };
        assert_eq!(failed.to_string(), "git log failed: fatal: bad");
    }

    #[test]
    fn the_last_commit_is_of_the_working_tree_itself() {
        let Some(dir) = fixture::repository(&[("a.rs", "x\n")]) else {
            return;
        };
        assert_eq!(last_commit(dir.path()), Err(Problem::NoCommits));
        fixture::commit_all(dir.path(), 1_709_164_800);
        assert_eq!(last_commit(dir.path()).as_deref(), Ok("2024-02-29"));
        // A subdirectory has no `.git` of its own.
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert_eq!(last_commit(&sub), Err(Problem::NotARepository));
    }
}
