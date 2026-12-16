//! Turning the scans of a directory at commits and now into reports of
//! what changed: by language or directory since one commit, or in total
//! across several.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{GroupDetail, Selection, rank_languages, sum};
use crate::cli::Unit;
use crate::compare::{Comparison, FileChange, FileCount};
use crate::git::Reference;
use crate::language::{Kind, Language};
use crate::scan::{Count, Scan, Skipped, Stats, Warning};

/// One language's line in a comparison.
#[derive(Debug, Serialize)]
pub struct ChangeRow {
    /// The language's display name.
    pub name: &'static str,
    /// How much the language grew since the commit, in the comparison's
    /// unit: negative when it shrank.
    pub change: i64,
    /// The rest of what is known about the language, present in a detailed
    /// comparison and written after `change`.
    #[serde(flatten)]
    pub detail: Option<ChangeDetail>,
}

/// What a detailed comparison adds to each language's row.
#[derive(Debug, Serialize)]
pub struct ChangeDetail {
    /// The language's category.
    pub kind: Kind,
    /// The language's totals at the commit.
    pub before: Stats,
    /// The language's totals now.
    pub after: Stats,
}

/// One directory's line in a comparison by directory.
#[derive(Debug, Serialize)]
pub struct GroupChangeRow {
    /// The directory below the root, `/`-separated, or `.` for the root's
    /// own files.
    pub path: String,
    /// How much the directory grew since the commit, in the comparison's
    /// unit: negative when it shrank.
    pub change: i64,
    /// The rest of what is known about the directory, present in a detailed
    /// comparison and written after `change`.
    #[serde(flatten)]
    pub detail: Option<GroupChangeDetail>,
}

/// What a detailed comparison adds to each directory's row.
#[derive(Debug, Serialize)]
pub struct GroupChangeDetail {
    /// The directory's totals at the commit.
    pub before: Stats,
    /// The directory's totals now.
    pub after: Stats,
    /// The directory's own comparison by language.
    pub languages: Vec<ChangeRow>,
}

/// What a comparison is broken down by.
#[derive(Debug)]
pub enum ChangeBreakdown {
    /// Language, largest change first.
    Languages(Vec<ChangeRow>),
    /// Directory, largest change first.
    Directories {
        /// How many levels below the root a directory reaches.
        depth: usize,
        /// The directories.
        rows: Vec<GroupChangeRow>,
    },
}

/// How many of the files a comparison covers changed, by how.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct FileSummary {
    /// Files covered now that were not at the commit.
    pub added: u64,
    /// Files covered at the commit that are not now.
    pub removed: u64,
    /// Files at the same path whose contents or language changed.
    pub modified: u64,
    /// Files that moved with their contents unchanged.
    pub renamed: u64,
}

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// It is covered now and was not at the commit.
    Added,
    /// It was covered at the commit and is not now.
    Removed,
    /// It is at the same path with other contents or another language.
    Modified,
    /// It moved with its contents unchanged.
    Renamed,
}

/// One changed file in a detailed comparison.
#[derive(Debug, Serialize)]
pub struct ChangedFile {
    /// Where the file is below the root, `/`-separated, or where it was
    /// when it was removed.
    pub path: String,
    /// How it changed.
    pub status: Status,
    /// Where it was, when it was renamed.
    pub previous_path: Option<String>,
    /// Its language now, or at the commit when it was removed.
    pub language: &'static str,
    /// How much it grew, in the comparison's unit: negative when it shrank.
    pub change: i64,
}

/// What a detailed comparison says of one of its two scans.
#[derive(Debug, Serialize)]
pub struct Side {
    /// Totals across the files the comparison covers.
    pub total: Stats,
    /// Files that matched no known language.
    pub unrecognized_files: u64,
    /// Files left out whatever their language.
    #[serde(rename = "skipped_files")]
    pub skipped: Skipped,
}

/// What a detailed comparison adds about its files and its scans.
#[derive(Debug, Serialize)]
pub struct DeltaDetail {
    /// The changed files the comparison covers, sorted by path.
    pub changed_files: Vec<ChangedFile>,
    /// The scan of the commit.
    pub before: Side,
    /// The scan of the directory as it is now.
    pub after: Side,
    /// Problems that left something out of either scan, sorted.
    pub warnings: Vec<Warning>,
}

/// What changed in a directory since a commit, ranked.
#[derive(Debug)]
pub struct Delta {
    /// What changes are measured in.
    pub unit: Unit,
    /// The commit compared with.
    pub reference: Reference,
    /// The ranked rows.
    pub breakdown: ChangeBreakdown,
    /// How much the rows grew in all: negative when they shrank.
    pub change: i64,
    /// How many covered files changed.
    pub files: FileSummary,
    /// What is known about the files and the scans, in a detailed
    /// comparison.
    pub detail: Option<DeltaDetail>,
}

impl Delta {
    /// Rank what `selection` covers in `comparison` by how much it changed:
    /// by language, or by the directory groups its scans made `depth`
    /// levels deep. With `detailed`, keep the totals of both scans and the
    /// changed files alongside.
    pub fn new(
        comparison: &Comparison,
        selection: &Selection,
        depth: Option<usize>,
        detailed: bool,
    ) -> Delta {
        let before = || selection.covered(&comparison.before.counts);
        let after = || selection.covered(&comparison.after.counts);
        let (breakdown, totals) = match depth {
            None => {
                let (rows, totals) = language_changes(before(), after(), selection, detailed);
                (ChangeBreakdown::Languages(rows), totals)
            }
            Some(depth) => {
                let (rows, totals) = group_changes(before(), after(), selection, detailed);
                (ChangeBreakdown::Directories { depth, rows }, totals)
            }
        };
        let mut changed: Vec<_> = comparison
            .changes
            .iter()
            .filter_map(|change| ChangedFile::new(change, selection))
            .collect();
        // A file removed where it was is not where its change is listed.
        changed.sort_by(|a, b| a.path.cmp(&b.path));
        let mut files = FileSummary::default();
        for file in &changed {
            *match file.status {
                Status::Added => &mut files.added,
                Status::Removed => &mut files.removed,
                Status::Modified => &mut files.modified,
                Status::Renamed => &mut files.renamed,
            } += 1;
        }
        let side = |scan: &Scan, total| Side {
            total,
            unrecognized_files: scan.unrecognized,
            skipped: scan.skipped,
        };
        Delta {
            unit: selection.unit,
            reference: comparison.reference.clone(),
            breakdown,
            change: selection.change(&totals.0, &totals.1),
            files,
            detail: detailed.then(|| DeltaDetail {
                changed_files: changed,
                before: side(&comparison.before, totals.0),
                after: side(&comparison.after, totals.1),
                warnings: comparison.warnings(),
            }),
        }
    }
}

impl Selection {
    /// How much the unit's part of `after` is over that of `before`.
    fn change(&self, before: &Stats, after: &Stats) -> i64 {
        difference(self.measure(before), self.measure(after))
    }
}

/// How much `after` is over `before`: negative when it is under.
pub fn difference(before: u64, after: u64) -> i64 {
    // No count comes near the limits; saturate rather than wrap there.
    if after >= before {
        i64::try_from(after - before).unwrap_or(i64::MAX)
    } else {
        i64::try_from(before - after).map_or(i64::MIN, |shrunk| -shrunk)
    }
}

impl ChangedFile {
    /// The row for `change` as far as `selection` covers the file: `None`
    /// when it covers it neither at the commit nor now.
    fn new(change: &FileChange, selection: &Selection) -> Option<ChangedFile> {
        let covered = |count: &Option<FileCount>| {
            count.filter(|count| selection.covers_language(count.language, count.code))
        };
        let (before, after) = (covered(&change.before), covered(&change.after));
        let status = match (&before, &after) {
            (None, None) => return None,
            (None, Some(_)) => Status::Added,
            (Some(_), None) => Status::Removed,
            (Some(_), Some(_)) if change.previous_path.is_some() => Status::Renamed,
            (Some(_), Some(_)) => Status::Modified,
        };
        let stats = |count: &Option<FileCount>| count.map(|c| c.stats).unwrap_or_default();
        // A file that moved out of what is covered was removed where it was.
        let path = match (status, &change.previous_path) {
            (Status::Removed, Some(previous)) => previous,
            _ => &change.path,
        };
        Some(ChangedFile {
            path: path.clone(),
            status,
            // A file that moved into what is covered was added to it.
            previous_path: match status {
                Status::Renamed => change.previous_path.clone(),
                _ => None,
            },
            language: after.or(before)?.language.name,
            change: selection.change(&stats(&before), &stats(&after)),
        })
    }
}

/// Order rows largest change first, whether growth or not, ties in name
/// order.
fn rank<T>(rows: &mut [T], key: impl Fn(&T) -> (i64, &str)) {
    rows.sort_by(|a, b| {
        let ((a_change, a_name), (b_change, b_name)) = (key(a), key(b));
        b_change
            .unsigned_abs()
            .cmp(&a_change.unsigned_abs())
            .then_with(|| a_name.cmp(b_name))
    });
}

/// Rank the languages of the counts `before` and `after` by how much each
/// changed, merging each one's groups, and return the totals of both.
fn language_changes<'c>(
    before: impl Iterator<Item = &'c Count>,
    after: impl Iterator<Item = &'c Count>,
    selection: &Selection,
    detailed: bool,
) -> (Vec<ChangeRow>, (Stats, Stats)) {
    let mut languages: BTreeMap<&str, (&'static Language, Stats, Stats)> = BTreeMap::new();
    let mut add = |count: &'c Count, now: bool| {
        let blank = (count.language, Stats::default(), Stats::default());
        let (_, was, is) = languages.entry(count.language.name).or_insert(blank);
        if now { is } else { was }.add(count.stats);
    };
    before.for_each(|count| add(count, false));
    after.for_each(|count| add(count, true));
    let totals = (
        sum(languages.values().map(|(_, before, _)| before)),
        sum(languages.values().map(|(_, _, after)| after)),
    );
    let mut rows: Vec<_> = languages
        .into_values()
        .map(|(language, before, after)| ChangeRow {
            name: language.name,
            change: selection.change(&before, &after),
            detail: detailed.then_some(ChangeDetail {
                kind: language.kind,
                before,
                after,
            }),
        })
        .collect();
    rank(&mut rows, |row| (row.change, row.name));
    (rows, totals)
}

/// Rank the directory groups of the counts `before` and `after` by how
/// much each changed, and return the totals of both.
fn group_changes<'c>(
    before: impl Iterator<Item = &'c Count>,
    after: impl Iterator<Item = &'c Count>,
    selection: &Selection,
    detailed: bool,
) -> (Vec<GroupChangeRow>, (Stats, Stats)) {
    let mut groups: BTreeMap<&str, (Vec<&Count>, Vec<&Count>)> = BTreeMap::new();
    for count in before {
        groups.entry(&count.group).or_default().0.push(count);
    }
    for count in after {
        groups.entry(&count.group).or_default().1.push(count);
    }
    let mut totals = (Stats::default(), Stats::default());
    let mut rows: Vec<_> = groups
        .into_iter()
        .map(|(path, (before, after))| {
            let (languages, (was, is)) =
                language_changes(before.into_iter(), after.into_iter(), selection, true);
            totals.0.add(was);
            totals.1.add(is);
            GroupChangeRow {
                path: path.to_owned(),
                change: selection.change(&was, &is),
                detail: detailed.then_some(GroupChangeDetail {
                    before: was,
                    after: is,
                    languages,
                }),
            }
        })
        .collect();
    rank(&mut rows, |row| (row.change, &row.path));
    (rows, totals)
}

/// The totals of a directory at one commit, or as it is now, in a trend.
#[derive(Debug, Serialize)]
pub struct TrendPoint {
    /// What named the commit, as it was given, or `None` for the directory
    /// as it is now.
    pub reference: Option<String>,
    /// The full id of the commit, if this is one.
    pub commit: Option<String>,
    /// The UTC day the commit was made, as `YYYY-MM-DD`, if this is one.
    pub date: Option<String>,
    /// The language with the largest share, if anything was counted.
    pub language: Option<&'static str>,
    /// The total in the trend's unit.
    pub total: u64,
    /// The rest of what is known, present in a detailed trend and written
    /// after `total`.
    #[serde(flatten)]
    pub detail: Option<GroupDetail>,
}

impl TrendPoint {
    /// The point for `scan`, of the commit `reference` names or, without
    /// one, of the directory as it is now.
    pub fn new(
        reference: Option<Reference>,
        scan: &Scan,
        selection: &Selection,
        detailed: bool,
    ) -> TrendPoint {
        let (languages, stats) = rank_languages(selection.covered(&scan.counts), selection, true);
        let (name, commit, date) = match reference {
            Some(reference) => (
                Some(reference.name),
                Some(reference.commit),
                Some(reference.date),
            ),
            None => (None, None, None),
        };
        TrendPoint {
            reference: name,
            commit,
            date,
            language: languages.first().map(|row| row.name),
            total: selection.measure(&stats),
            detail: detailed.then_some(GroupDetail { stats, languages }),
        }
    }
}

/// The totals of a directory at each of several commits and now.
#[derive(Debug)]
pub struct Trend {
    /// What the totals are totals of.
    pub unit: Unit,
    /// The commits in the order given, then the directory as it is now.
    pub points: Vec<TrendPoint>,
    /// Problems that left something out, sorted, in a detailed trend.
    pub warnings: Option<Vec<Warning>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language;

    /// A count of `files` files of `lines` lines, ten bytes each, in `group`.
    fn count(group: &str, name: &str, files: u64, lines: u64) -> Count {
        let language = language::named(name).unwrap();
        Count {
            group: group.to_owned(),
            language,
            code: language.kind.is_code(),
            stats: Stats {
                files,
                lines,
                bytes: lines * 10,
            },
        }
    }

    fn scan(counts: Vec<Count>) -> Scan {
        Scan {
            counts,
            ..Scan::default()
        }
    }

    fn reference() -> Reference {
        Reference {
            name: String::from("v1"),
            commit: String::from("1a2b3c4d5e6f"),
            date: String::from("2026-11-28"),
        }
    }

    fn comparison(before: Vec<Count>, after: Vec<Count>) -> Comparison {
        Comparison {
            reference: reference(),
            before: scan(before),
            after: scan(after),
            changes: Vec::new(),
        }
    }

    fn by(unit: Unit) -> Selection {
        Selection {
            unit,
            ..Selection::default()
        }
    }

    /// Each row's name and change.
    fn changes(delta: &Delta) -> Vec<(&str, i64)> {
        match &delta.breakdown {
            ChangeBreakdown::Languages(rows) => rows.iter().map(|r| (r.name, r.change)).collect(),
            ChangeBreakdown::Directories { rows, .. } => {
                rows.iter().map(|r| (r.path.as_str(), r.change)).collect()
            }
        }
    }

    #[test]
    fn ranks_languages_by_how_much_they_changed() {
        let comparison = comparison(
            vec![
                count(".", "Rust", 2, 10),
                count(".", "Python", 3, 50),
                count(".", "C", 1, 7),
                count(".", "Go", 1, 5),
            ],
            vec![
                count(".", "Rust", 3, 30),
                count(".", "Python", 1, 10),
                count(".", "C", 4, 7),
                count(".", "Shell", 1, 20),
            ],
        );
        let delta = Delta::new(&comparison, &by(Unit::Lines), None, false);
        // The largest change leads whether growth or not, ties by name.
        assert_eq!(
            changes(&delta),
            [
                ("Python", -40),
                ("Rust", 20),
                ("Shell", 20),
                ("Go", -5),
                ("C", 0)
            ]
        );
        assert_eq!(delta.change, -5);
        assert_eq!(delta.reference, reference());
        assert!(delta.detail.is_none());
        let delta = Delta::new(&comparison, &by(Unit::Files), None, false);
        assert_eq!(
            changes(&delta),
            [
                ("C", 3),
                ("Python", -2),
                ("Go", -1),
                ("Rust", 1),
                ("Shell", 1)
            ]
        );
        assert_eq!(delta.change, 2);
        let delta = Delta::new(&comparison, &by(Unit::Bytes), None, false);
        assert_eq!(delta.change, -50);
    }

    #[test]
    fn detail_keeps_both_sides() {
        let comparison = comparison(
            vec![count("a", "Rust", 1, 10), count("b", "Rust", 1, 5)],
            vec![count("a", "Rust", 2, 12), count(".", "Markdown", 1, 9)],
        );
        let delta = Delta::new(&comparison, &by(Unit::Lines), None, true);
        let ChangeBreakdown::Languages(rows) = &delta.breakdown else {
            panic!("{delta:?}");
        };
        // A language merges its groups, and prose is not covered.
        assert_eq!(rows.len(), 1);
        let detail = rows[0].detail.as_ref().unwrap();
        assert_eq!((detail.before.files, detail.before.lines), (2, 15));
        assert_eq!((detail.after.files, detail.after.lines), (2, 12));
        let detail = delta.detail.unwrap();
        assert_eq!(detail.before.total.lines, 15);
        assert_eq!(detail.after.total.lines, 12);
        assert_eq!(delta.change, -3);
    }

    #[test]
    fn directories_add_up_to_the_languages() {
        let comparison = comparison(
            vec![
                count(".", "Rust", 1, 1),
                count("a", "Rust", 1, 10),
                count("gone", "Python", 2, 6),
            ],
            vec![
                count(".", "Rust", 1, 1),
                count("a", "Rust", 1, 4),
                count("a", "Python", 1, 9),
                count("new", "Go", 1, 6),
            ],
        );
        for unit in [Unit::Lines, Unit::Bytes, Unit::Files] {
            let directories = Delta::new(&comparison, &by(unit), Some(1), true);
            let languages = Delta::new(&comparison, &by(unit), None, true);
            assert_eq!(directories.change, languages.change, "{unit:?}");
            let totals = |delta: &Delta| {
                let detail = delta.detail.as_ref().unwrap();
                (detail.before.total, detail.after.total)
            };
            assert_eq!(totals(&directories), totals(&languages), "{unit:?}");
        }
        let delta = Delta::new(&comparison, &by(Unit::Lines), Some(1), true);
        assert_eq!(
            changes(&delta),
            [("gone", -6), ("new", 6), ("a", 3), (".", 0)]
        );
        let ChangeBreakdown::Directories { depth, rows } = &delta.breakdown else {
            panic!("{delta:?}");
        };
        assert_eq!(*depth, 1);
        let a = rows[2].detail.as_ref().unwrap();
        let languages: Vec<_> = a.languages.iter().map(|r| (r.name, r.change)).collect();
        assert_eq!(languages, [("Python", 9), ("Rust", -6)]);
    }

    /// A change of the file at `path`, of `before` and `after` lines in the
    /// languages named.
    fn change(path: &str, before: Option<(&str, u64)>, after: Option<(&str, u64)>) -> FileChange {
        let count = |side: Option<(&str, u64)>| {
            side.map(|(name, lines)| {
                let language = language::named(name).unwrap();
                FileCount {
                    language,
                    code: language.kind.is_code(),
                    stats: Stats {
                        files: 1,
                        lines,
                        bytes: lines * 10,
                    },
                }
            })
        };
        FileChange {
            path: path.to_owned(),
            previous_path: None,
            before: count(before),
            after: count(after),
        }
    }

    #[test]
    fn files_are_summed_up_by_how_they_changed() {
        let mut comparison = comparison(Vec::new(), Vec::new());
        let mut moved = change("lib/d.rs", Some(("Rust", 4)), Some(("Rust", 4)));
        moved.previous_path = Some(String::from("d.rs"));
        // It moved, but from what is not covered into what is.
        let mut promoted = change("e.rs", Some(("Markdown", 2)), Some(("Rust", 2)));
        promoted.previous_path = Some(String::from("e.md"));
        // And this one out of what is covered: it is gone from where it was.
        let mut demoted = change("z.md", Some(("Rust", 9)), Some(("Markdown", 9)));
        demoted.previous_path = Some(String::from("b/was.rs"));
        comparison.changes = vec![
            change("a.rs", Some(("Rust", 3)), Some(("Rust", 8))),
            change("b.rs", None, Some(("Rust", 5))),
            change("c.py", Some(("Python", 7)), None),
            promoted,
            change("f.md", Some(("Markdown", 1)), Some(("Markdown", 2))),
            change("g.h", Some(("C", 6)), Some(("C++", 6))),
            moved,
            demoted,
        ];
        let delta = Delta::new(&comparison, &by(Unit::Lines), None, true);
        let expected = FileSummary {
            added: 2,
            removed: 2,
            modified: 2,
            renamed: 1,
        };
        assert_eq!(delta.files, expected);
        let files: Vec<_> = delta
            .detail
            .unwrap()
            .changed_files
            .iter()
            .map(|f| (f.path.clone(), f.status, f.language, f.change))
            .collect();
        assert_eq!(
            files,
            [
                (String::from("a.rs"), Status::Modified, "Rust", 5),
                (String::from("b.rs"), Status::Added, "Rust", 5),
                (String::from("b/was.rs"), Status::Removed, "Rust", -9),
                (String::from("c.py"), Status::Removed, "Python", -7),
                (String::from("e.rs"), Status::Added, "Rust", 2),
                (String::from("g.h"), Status::Modified, "C++", 0),
                (String::from("lib/d.rs"), Status::Renamed, "Rust", 0),
            ]
        );
        // The summary is kept without the detail, and follows the coverage.
        let all = Selection {
            all_languages: true,
            ..Selection::default()
        };
        let delta = Delta::new(&comparison, &all, None, false);
        assert_eq!((delta.files.modified, delta.files.renamed), (3, 3));
        assert!(delta.detail.is_none());
        let only = Selection {
            languages: vec![language::named("Python").unwrap()],
            ..Selection::default()
        };
        let delta = Delta::new(&comparison, &only, None, false);
        let expected = FileSummary {
            removed: 1,
            ..FileSummary::default()
        };
        assert_eq!(delta.files, expected);
    }

    #[test]
    fn differences_are_signed_and_never_wrap() {
        assert_eq!(difference(3, 10), 7);
        assert_eq!(difference(10, 3), -7);
        assert_eq!(difference(5, 5), 0);
        assert_eq!(difference(0, u64::MAX), i64::MAX);
        assert_eq!(difference(u64::MAX, 0), i64::MIN);
    }

    #[test]
    fn a_trend_point_leads_with_its_largest_language() {
        let scan = scan(vec![count(".", "Rust", 1, 1), count(".", "Python", 1, 3)]);
        let point = TrendPoint::new(Some(reference()), &scan, &by(Unit::Lines), false);
        assert_eq!(point.reference.as_deref(), Some("v1"));
        assert_eq!(point.date.as_deref(), Some("2026-11-28"));
        assert_eq!((point.language, point.total), (Some("Python"), 4));
        assert!(point.detail.is_none());
        let now = TrendPoint::new(None, &Scan::default(), &by(Unit::Files), true);
        assert_eq!((now.reference, now.commit, now.date), (None, None, None));
        assert_eq!((now.language, now.total), (None, 0));
        assert!(now.detail.is_some());
    }
}
