//! Asking the `git` program about a directory's history.

mod activity;

use std::path::Path;
use std::process::{Command, Stdio};

pub use self::activity::{Activity, recent};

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

/// Run git with `args` on the repository around `dir` and return what it
/// printed, or `None` when it is not installed or fails, as it does outside
/// a repository or in one without commits.
fn run(dir: &Path, args: &[&str]) -> Option<String> {
    let mut git = Command::new("git");
    // Set by a git hook, say, these would have git read the repository they
    // name in place of the one around `dir`.
    for variable in REPOSITORY_VARIABLES {
        git.env_remove(variable);
    }
    let output = git
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The day of the latest commit on the branch checked out in the working
/// tree `dir`, whose `.git` is a directory or a linked worktree's file, as
/// `YYYY-MM-DD` in UTC, or `None` when git cannot tell.
pub fn last_commit(dir: &Path) -> Option<String> {
    // Naming the git directory keeps git from reading a repository above
    // `dir` when `dir/.git` is not one.
    let stdout = run(dir, &["--git-dir=.git", "log", "-1", "--format=%ct"])?;
    // Like `recent`, skip anything that is not a commit time.
    let time = stdout.lines().find_map(|line| line.trim().parse().ok())?;
    Some(day(time))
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

#[cfg(test)]
mod tests {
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
}
