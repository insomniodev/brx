//! Telling which counted files differ between two scans of one directory:
//! what it held at a commit and what it holds now.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::git::Reference;
use crate::language::Language;
use crate::scan::{Measured, Scan, Stats, Warning};

/// A directory as it was at a commit and as it is now.
#[derive(Debug, Clone)]
pub struct Comparison {
    /// The commit compared with.
    pub reference: Reference,
    /// The scan of what the directory held at the commit.
    pub before: Scan,
    /// The scan of what it holds now.
    pub after: Scan,
    /// The counted files that are not the same in both, sorted by path.
    pub changes: Vec<FileChange>,
}

impl Comparison {
    /// The problems that left something out of either scan, sorted.
    pub fn warnings(&self) -> Vec<Warning> {
        let mut warnings = [&self.before.warnings[..], &self.after.warnings[..]].concat();
        warnings.sort();
        warnings
    }
}

/// A commit's scan of a directory.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The commit.
    pub reference: Reference,
    /// The scan of what the directory held at the commit.
    pub scan: Scan,
}

/// One counted file that is not the same at the commit and now.
#[derive(Debug, Clone)]
pub struct FileChange {
    /// Where the file is below the root, `/`-separated, or where it was
    /// when it is gone.
    pub path: String,
    /// Where the file was, when it moved with its contents unchanged.
    pub previous_path: Option<String>,
    /// What the file counted for at the commit, if it was counted.
    pub before: Option<FileCount>,
    /// What the file counts for now, if it is counted.
    pub after: Option<FileCount>,
}

/// What one file counts for in a scan.
#[derive(Debug, Clone, Copy)]
pub struct FileCount {
    /// The file's language.
    pub language: &'static Language,
    /// Whether the file counts as code.
    pub code: bool,
    /// The file's totals.
    pub stats: Stats,
}

impl FileCount {
    /// What `file` counted for.
    fn of(file: &Measured) -> FileCount {
        FileCount {
            language: file.language,
            code: file.code,
            stats: file.stats,
        }
    }
}

/// Whether two files hold the same contents, as far as their sizes and
/// hashes tell.
fn same_contents(a: &Measured, b: &Measured) -> bool {
    a.hash == b.hash && a.stats == b.stats
}

/// The files that differ between `before` and `after`, each sorted by path:
/// those at one path whose contents or classification changed, those only
/// in `after`, and those only in `before`. A file only in `after` with the
/// contents of one only in `before` moved there, unless it is empty, as
/// empty files are all alike.
pub(crate) fn changes(before: &[Measured], after: &[Measured]) -> Vec<FileChange> {
    let now: HashMap<&str, &Measured> = after.iter().map(|f| (f.path.as_str(), f)).collect();
    let then: HashSet<&str> = before.iter().map(|f| f.path.as_str()).collect();
    let mut changes = Vec::new();
    // Files that are gone, by their contents, in path order.
    let mut gone: HashMap<(u64, u64), VecDeque<&Measured>> = HashMap::new();
    let mut removed = Vec::new();
    for file in before {
        match now.get(file.path.as_str()) {
            Some(&current) => {
                let same = same_contents(file, current)
                    && file.language.name == current.language.name
                    && file.code == current.code;
                if !same {
                    changes.push(FileChange {
                        path: file.path.clone(),
                        previous_path: None,
                        before: Some(FileCount::of(file)),
                        after: Some(FileCount::of(current)),
                    });
                }
            }
            None if file.stats.bytes > 0 => {
                let alike = gone.entry((file.hash, file.stats.bytes)).or_default();
                alike.push_back(file);
            }
            None => removed.push(file),
        }
    }
    for file in after.iter().filter(|f| !then.contains(f.path.as_str())) {
        let alike = gone.get_mut(&(file.hash, file.stats.bytes));
        let from = alike.and_then(VecDeque::pop_front);
        changes.push(FileChange {
            path: file.path.clone(),
            previous_path: from.map(|from| from.path.clone()),
            before: from.map(FileCount::of),
            after: Some(FileCount::of(file)),
        });
    }
    removed.extend(gone.into_values().flatten());
    changes.extend(removed.into_iter().map(|file| FileChange {
        path: file.path.clone(),
        previous_path: None,
        before: Some(FileCount::of(file)),
        after: None,
    }));
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language;

    /// A file at `path` in `language` whose `contents` stand for its hash,
    /// one line and one byte for each of their bytes.
    fn file(path: &str, language: &str, contents: &str) -> Measured {
        let language = language::named(language).unwrap();
        let size = contents.len() as u64;
        Measured {
            path: path.to_owned(),
            language,
            code: language.kind.is_code(),
            stats: Stats {
                files: 1,
                lines: size,
                bytes: size,
            },
            hash: contents.bytes().fold(7, |hash, b| hash * 31 + u64::from(b)),
        }
    }

    /// A change as (path, previous path, lines before, lines after).
    type Told<'c> = (&'c str, Option<&'c str>, Option<u64>, Option<u64>);

    /// Each change, as it is told apart.
    fn told(changes: &[FileChange]) -> Vec<Told<'_>> {
        let lines = |count: &Option<FileCount>| count.map(|c| c.stats.lines);
        changes
            .iter()
            .map(|c| {
                let previous = c.previous_path.as_deref();
                (c.path.as_str(), previous, lines(&c.before), lines(&c.after))
            })
            .collect()
    }

    #[test]
    fn unchanged_files_are_no_change() {
        let files = [file("a.rs", "Rust", "aa"), file("b/c.py", "Python", "c")];
        assert!(changes(&files, &files).is_empty());
        assert!(changes(&[], &[]).is_empty());
    }

    #[test]
    fn tells_edits_additions_and_removals() {
        let before = [
            file("a.rs", "Rust", "aa"),
            file("gone.rs", "Rust", "ggg"),
            file("same.rs", "Rust", "s"),
        ];
        let after = [
            file("a.rs", "Rust", "aaaa"),
            file("new.rs", "Rust", "n"),
            file("same.rs", "Rust", "s"),
        ];
        assert_eq!(
            told(&changes(&before, &after)),
            [
                ("a.rs", None, Some(2), Some(4)),
                ("gone.rs", None, Some(3), None),
                ("new.rs", None, None, Some(1)),
            ]
        );
        // From nothing, everything is new.
        assert_eq!(
            told(&changes(&[], &after)),
            [
                ("a.rs", None, None, Some(4)),
                ("new.rs", None, None, Some(1)),
                ("same.rs", None, None, Some(1)),
            ]
        );
    }

    #[test]
    fn an_edit_that_keeps_the_size_is_a_change() {
        let before = [file("a.rs", "Rust", "ab")];
        let after = [file("a.rs", "Rust", "ba")];
        assert_eq!(
            told(&changes(&before, &after)),
            [("a.rs", None, Some(2), Some(2))]
        );
    }

    #[test]
    fn a_file_that_counts_differently_is_a_change() {
        let before = [file("a.h", "C", "x"), file("b.md", "Markdown", "y")];
        let mut counted = file("b.md", "Markdown", "y");
        counted.code = true;
        let after = [file("a.h", "C++", "x"), counted];
        let changes = changes(&before, &after);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].before.unwrap().language.name, "C");
        assert_eq!(changes[0].after.unwrap().language.name, "C++");
        assert!(!changes[1].before.unwrap().code && changes[1].after.unwrap().code);
    }

    #[test]
    fn a_file_that_moved_unchanged_is_one_change() {
        let before = [
            file("a.rs", "Rust", "moved"),
            file("b.rs", "Rust", "edited"),
            file("twin1.rs", "Rust", "twin"),
            file("twin2.rs", "Rust", "twin"),
        ];
        let after = [
            file("lib/a.rs", "Rust", "moved"),
            file("lib/b.rs", "Rust", "edited!"),
            file("lib/twin.rs", "Rust", "twin"),
            file("z.c", "C", "twin"),
            file("z.py", "Python", "twin"),
        ];
        assert_eq!(
            told(&changes(&before, &after)),
            [
                ("b.rs", None, Some(6), None),
                ("lib/a.rs", Some("a.rs"), Some(5), Some(5)),
                ("lib/b.rs", None, None, Some(7)),
                // Files alike pair up in path order, and the rest is new.
                ("lib/twin.rs", Some("twin1.rs"), Some(4), Some(4)),
                ("z.c", Some("twin2.rs"), Some(4), Some(4)),
                ("z.py", None, None, Some(4)),
            ]
        );
    }

    #[test]
    fn empty_files_never_move() {
        let before = [file("a/__init__.py", "Python", "")];
        let after = [file("b/__init__.py", "Python", "")];
        assert_eq!(
            told(&changes(&before, &after)),
            [
                ("a/__init__.py", None, Some(0), None),
                ("b/__init__.py", None, None, Some(0)),
            ]
        );
    }
}
