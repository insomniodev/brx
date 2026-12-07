//! What git says about a working tree: its branch, history and changes.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use super::{Problem, commit_times, day, head, probe, run};

/// What git says about the working tree around a directory, scoped to the
/// directory where noted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitSummary {
    /// The checked-out branch, or `None` when HEAD is detached; an unborn
    /// branch still has its name.
    pub branch: Option<String>,
    /// The full id of the commit HEAD points at, or `None` before the
    /// first commit.
    pub head: Option<String>,
    /// Whether the repository is a shallow clone, whose history stops early.
    pub shallow: bool,
    /// Commits reachable from HEAD that changed anything under the directory.
    pub commits: u64,
    /// Distinct authors of those commits, by name and email after `.mailmap`.
    pub contributors: u64,
    /// The UTC day, as `YYYY-MM-DD`, of the latest of those commits.
    pub last_commit: Option<String>,
    /// Lines of tracked files under the directory that differ from HEAD.
    pub changes: Changes,
    /// Files under the directory that git neither tracks nor ignores.
    pub untracked_files: u64,
}

/// Lines changed in tracked files, counted as `git diff --numstat` does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Changes {
    /// Lines added.
    pub insertions: u64,
    /// Lines removed.
    pub deletions: u64,
}

/// Ask git about the working tree around `dir`: the branch, HEAD and
/// whether the clone is shallow for the whole repository, and the history
/// and changes under `dir`. An empty repository is no problem: it has a
/// branch, no head and no commits.
pub fn summary(dir: &Path) -> Result<GitSummary, Problem> {
    let probed = probe(dir, &["--git-path", "shallow"])?;
    // `--git-path` works on gits older than `--is-shallow-repository`: the
    // file it names exists only in a shallow clone.
    let shallow = probed
        .lines()
        .nth(1)
        .is_some_and(|path| dir.join(path).exists());
    let branch = branch(dir)?;
    let head = head(dir, &[])?;
    let (mut commits, mut contributors, mut last_commit) = (0, 0, None);
    if head.is_some() {
        let stdout = run(dir, &["log", "-1", "--format=%ct", "--", "."])?;
        last_commit = commit_times(&stdout).next().map(day);
        // Read history once: each author's line counts their commits.
        let stdout = run(dir, &["shortlog", "-sne", "HEAD", "--", "."])?;
        (commits, contributors) = authors(&stdout);
    }
    let base = match &head {
        Some(head) => head.clone(),
        // The empty tree, in whatever hash the repository uses.
        None => run(dir, &["hash-object", "-t", "tree", "--stdin"])?
            .trim()
            .to_owned(),
    };
    let numstat = run(dir, &["diff-index", "--numstat", "-z", &base, "--", "."])?;
    let untracked = run(
        dir,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
    )?;
    Ok(GitSummary {
        branch,
        head,
        shallow,
        commits,
        contributors,
        last_commit,
        changes: changes(&numstat),
        untracked_files: untracked.split('\0').filter(|p| !p.is_empty()).count() as u64,
    })
}

/// The branch HEAD names, or `None` when it is detached.
fn branch(dir: &Path) -> Result<Option<String>, Problem> {
    let run = super::git(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    match run.code {
        Some(0) => Ok(run.stdout.lines().next().map(str::to_owned)),
        // Detached: HEAD is no symbolic reference.
        Some(1) => Ok(None),
        _ => Err(run.problem()),
    }
}

/// The commits and distinct authors `git shortlog -sne` lists, skipping
/// any line that is not a count, a tab and an author.
fn authors(stdout: &str) -> (u64, u64) {
    let mut seen = HashSet::new();
    let mut commits = 0;
    for line in stdout.lines() {
        let Some((count, author)) = line.trim_start().split_once('\t') else {
            continue;
        };
        if let Ok(count) = count.parse::<u64>() {
            commits += count;
            seen.insert(author);
        }
    }
    (commits, seen.len() as u64)
}

/// The lines added and removed in the records `git diff --numstat -z`
/// prints, where a binary file's `-` adds nothing.
fn changes(numstat: &str) -> Changes {
    let mut changes = Changes::default();
    // Each record is `added`, a tab, `deleted`, a tab and the path, ended by
    // a NUL. A path cannot hold a NUL, so splitting at them is safe.
    for record in numstat.split('\0') {
        let mut fields = record.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(_)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if let (Ok(added), Ok(deleted)) = (added.parse::<u64>(), deleted.parse::<u64>()) {
            changes.insertions += added;
            changes.deletions += deleted;
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::fixture::{self, commit_all, commit_all_as, git};
    use super::*;

    /// A summary of `dir`, which must succeed.
    fn of(dir: &Path) -> GitSummary {
        summary(dir).unwrap()
    }

    #[test]
    fn counts_commits_and_distinct_authors_from_shortlog() {
        let stdout = "     3\tAda <ada@example.com>\n\
                      \x20    1\tBob <bob@example.com>\n\
                      gpg: Signature made\n\
                      \x20    2\tAda <ada@example.org>\n";
        assert_eq!(authors(stdout), (6, 3));
        assert_eq!(authors(""), (0, 0));
    }

    #[test]
    fn adds_up_numstat_records_and_skips_binary_files() {
        let numstat = concat!(
            "3\t1\tsrc/a.rs\0",
            "-\t-\timage.png\0",
            "0\t0\tweird\tname\n.rs\0",
        );
        assert_eq!(
            changes(numstat),
            Changes {
                insertions: 3,
                deletions: 1
            }
        );
        assert_eq!(changes(""), Changes::default());
    }

    #[test]
    fn summarizes_history_and_changes_under_the_directory() {
        let Some(dir) = fixture::repository(&[("a.rs", "1\n2\n"), ("sub/b.rs", "1\n")]) else {
            return;
        };
        let root = dir.path();
        commit_all_as(root, 1_709_164_800, "Ada <ada@example.com>");
        fixture::write(root, &[("sub/b.rs", "1\n2\n")]);
        commit_all_as(root, 1_709_251_200, "Bob <bob@example.com>");
        fixture::write(root, &[("a.rs", "x\n")]);
        commit_all_as(root, 1_709_337_600, "Ada <ada@example.com>");
        // A modified file, a staged one, a binary file and untracked ones.
        fixture::write(
            root,
            &[
                ("a.rs", "x\ny\nz\n"),
                ("sub/b.rs", "1\n"),
                ("sub/c.rs", "new\n"),
                ("sub/d.rs", "untracked\n"),
                ("e.rs", "untracked\n"),
                (".gitignore", "ignored.rs\n"),
                ("ignored.rs", "x\n"),
            ],
        );
        fs::write(root.join("sub/bin"), b"\0\x01\x02").unwrap();
        git(root, &["add", "sub/c.rs", "sub/bin"]);

        let whole = of(root);
        let head = git(root, &["rev-parse", "HEAD"]).trim().to_owned();
        assert_eq!(whole.branch.as_deref(), Some("main"));
        assert_eq!(whole.head, Some(head));
        assert!(!whole.shallow);
        assert_eq!((whole.commits, whole.contributors), (3, 2));
        assert_eq!(whole.last_commit.as_deref(), Some("2024-03-02"));
        // a.rs: 1 line to 3, its first kept; b.rs: 2 to 1; c.rs: 1 new.
        assert_eq!(
            whole.changes,
            Changes {
                insertions: 3,
                deletions: 1
            }
        );
        // sub/d.rs, e.rs and .gitignore; ignored.rs is ignored.
        assert_eq!(whole.untracked_files, 3);

        let sub = of(&root.join("sub"));
        assert_eq!(sub.branch.as_deref(), Some("main"));
        assert_eq!((sub.commits, sub.contributors), (2, 2));
        assert_eq!(sub.last_commit.as_deref(), Some("2024-03-01"));
        assert_eq!(
            sub.changes,
            Changes {
                insertions: 1,
                deletions: 1
            }
        );
        assert_eq!(sub.untracked_files, 1);
    }

    #[test]
    fn a_detached_head_has_no_branch() {
        let Some(dir) = fixture::repository(&[("a.rs", "1\n")]) else {
            return;
        };
        commit_all(dir.path(), 1_700_000_000);
        git(dir.path(), &["checkout", "--quiet", "--detach"]);
        let summary = of(dir.path());
        assert_eq!(summary.branch, None);
        assert!(summary.head.is_some());
        assert_eq!(summary.commits, 1);
    }

    #[test]
    fn an_empty_repository_has_a_branch_and_no_history() {
        let Some(dir) = fixture::repository(&[("a.rs", "1\n2\n"), ("b.rs", "1\n")]) else {
            return;
        };
        git(dir.path(), &["add", "a.rs"]);
        fixture::write(dir.path(), &[("a.rs", "1\n2\n3\n")]);
        assert_eq!(
            of(dir.path()),
            GitSummary {
                branch: Some(String::from("main")),
                head: None,
                shallow: false,
                commits: 0,
                contributors: 0,
                last_commit: None,
                // The tracked a.rs as it now is, against the empty tree.
                changes: Changes {
                    insertions: 3,
                    deletions: 0
                },
                untracked_files: 1,
            }
        );
    }

    #[test]
    fn a_shallow_clone_says_so() {
        let Some(origin) = fixture::repository(&[("a.rs", "1\n")]) else {
            return;
        };
        commit_all(origin.path(), 1_700_000_000);
        fixture::write(origin.path(), &[("a.rs", "2\n")]);
        commit_all(origin.path(), 1_700_100_000);
        let clone = tempfile::TempDir::new().unwrap();
        let target = clone.path().join("clone");
        // `--no-local` clones through the transport, which honors `--depth`.
        let (origin_path, target_path) = (origin.path().to_str(), target.to_str());
        let args = ["clone", "--quiet", "--no-local", "--depth", "1"];
        let paths = [origin_path.unwrap(), target_path.unwrap()];
        git(clone.path(), &[&args[..], &paths].concat());
        let summary = of(&target);
        assert!(summary.shallow);
        assert_eq!(summary.commits, 1);
        assert!(!of(origin.path()).shallow);
    }

    #[test]
    fn outside_a_repository_there_is_no_summary() {
        let Some(dir) = fixture::outside_any_repository() else {
            return;
        };
        assert_eq!(summary(dir.path()), Err(Problem::NotARepository));
    }
}
