//! Turning scans into ranked breakdowns, and printing them.

mod compare;
mod json;
mod text;

use std::collections::BTreeMap;

use serde::Serialize;

pub use self::compare::{Delta, Trend, TrendPoint};
pub use self::json::{write_delta_json, write_json, write_overview_json, write_trend_json};
pub use self::text::{write_delta_text, write_overview_text, write_text, write_trend_text};
use crate::cli::{Sort, Unit};
use crate::git::{Activity, GitSummary};
use crate::language::{Kind, Language};
use crate::project::{Ecosystem, Fact, Project};
use crate::scan::{Count, Scan, Skipped, Stats, Warning};

/// Which counted files a report covers, and what it measures them in.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// What shares are shares of.
    pub unit: Unit,
    /// The only languages to cover, whatever their kind, when there are any.
    pub languages: Vec<&'static Language>,
    /// Cover data and prose too, not only code.
    pub all_languages: bool,
}

impl Selection {
    /// Whether the report covers the files of `count`.
    fn covers(&self, count: &Count) -> bool {
        self.covers_language(count.language, count.code)
    }

    /// Whether the report covers files of `language` that count as `code`
    /// or not.
    fn covers_language(&self, language: &Language, code: bool) -> bool {
        if self.languages.is_empty() {
            code || self.all_languages
        } else {
            self.languages.iter().any(|l| l.name == language.name)
        }
    }

    /// The part of `stats` the unit measures.
    fn measure(&self, stats: &Stats) -> u64 {
        match self.unit {
            Unit::Lines => stats.lines,
            Unit::Bytes => stats.bytes,
            Unit::Files => stats.files,
        }
    }

    /// The covered counts of `counts`.
    fn covered<'c>(&self, counts: &'c [Count]) -> impl Iterator<Item = &'c Count> {
        counts.iter().filter(|count| self.covers(count))
    }

    /// Order largest first by the unit, ties in name order.
    fn rank<T>(&self, items: &mut [T], key: impl Fn(&T) -> (&Stats, &str)) {
        items.sort_by(|a, b| {
            let ((a_stats, a_name), (b_stats, b_name)) = (key(a), key(b));
            self.measure(b_stats)
                .cmp(&self.measure(a_stats))
                .then_with(|| a_name.cmp(b_name))
        });
    }
}

/// One language's line in a breakdown.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The language's display name.
    pub name: &'static str,
    /// Share of the breakdown's total, in its unit, from 0 to 100.
    pub percent: f64,
    /// The rest of what is known about the language, present in a detailed
    /// report and written after `percent`.
    #[serde(flatten)]
    pub detail: Option<RowDetail>,
}

/// What a detailed report adds to each language's row.
#[derive(Debug, Serialize)]
pub struct RowDetail {
    /// The language's category.
    pub kind: Kind,
    /// The language's totals, written as `files`, `lines` and `bytes`.
    #[serde(flatten)]
    pub stats: Stats,
}

/// One directory's line in a breakdown by directory.
#[derive(Debug, Serialize)]
pub struct GroupRow {
    /// The directory below the root, `/`-separated, or `.` for the root's
    /// own files.
    pub path: String,
    /// Share of the breakdown's total, in its unit, from 0 to 100.
    pub percent: f64,
    /// The rest of what is known about the directory, present in a detailed
    /// report and written after `percent`.
    #[serde(flatten)]
    pub detail: Option<GroupDetail>,
}

/// What a detailed report adds to each directory's row.
#[derive(Debug, Serialize)]
pub struct GroupDetail {
    /// The directory's totals, written as `files`, `lines` and `bytes`.
    #[serde(flatten)]
    pub stats: Stats,
    /// The directory's own breakdown by language.
    pub languages: Vec<Row>,
}

/// What a breakdown is broken down by.
#[derive(Debug)]
pub enum Breakdown {
    /// Language, largest first.
    Languages(Vec<Row>),
    /// Directory, largest first.
    Directories {
        /// How many levels below the root a directory reaches.
        depth: usize,
        /// The directories.
        rows: Vec<GroupRow>,
    },
}

/// The ranked breakdown of one scan, and the sections asked for beside it.
#[derive(Debug)]
pub struct Report {
    /// What shares are shares of.
    pub unit: Unit,
    /// The ranked rows.
    pub breakdown: Breakdown,
    /// What is known about the scan as a whole, in a detailed report.
    pub detail: Option<Summary>,
    /// Recent work on the directory, which `run` adds when asked and git
    /// can tell, the scan not knowing it.
    pub activity: Option<Activity>,
    /// What git says about the repository, which `run` adds when asked.
    pub git: Option<GitSummary>,
    /// The projects found in the directory, when asked for.
    pub projects: Option<Vec<ProjectRow>>,
}

/// What a detailed report adds about the scan as a whole.
#[derive(Debug, Serialize)]
pub struct Summary {
    /// Totals across the report's rows.
    pub total: Stats,
    /// Files that matched no known language.
    pub unrecognized_files: u64,
    /// Files left out whatever their language.
    #[serde(rename = "skipped_files")]
    pub skipped: Skipped,
    /// Problems that left something out, in the scan's order.
    pub warnings: Vec<Warning>,
}

impl Report {
    /// Rank the languages `selection` covers in `scan`. With `detailed`,
    /// keep everything else known about them, and about the scan, alongside.
    pub fn languages(scan: &Scan, selection: &Selection, detailed: bool) -> Report {
        let (rows, total) = rank_languages(selection.covered(&scan.counts), selection, detailed);
        Report::new(
            selection.unit,
            Breakdown::Languages(rows),
            detailed.then(|| Summary::new(scan, total)),
        )
    }

    /// Rank the directory groups of `scan`, made `depth` levels deep, by the
    /// files `selection` covers in them. With `detailed`, keep each one's
    /// totals and languages, and what is known about the scan, alongside.
    pub fn directories(scan: &Scan, selection: &Selection, depth: usize, detailed: bool) -> Report {
        let mut groups: BTreeMap<&str, Vec<&Count>> = BTreeMap::new();
        for count in selection.covered(&scan.counts) {
            groups.entry(&count.group).or_default().push(count);
        }
        let mut groups: Vec<_> = groups
            .into_iter()
            .map(|(path, counts)| (path, sum(counts.iter().map(|c| &c.stats)), counts))
            .collect();
        selection.rank(&mut groups, |(path, stats, _)| (stats, path));
        let total = sum(groups.iter().map(|(_, stats, _)| stats));

        let rows = groups
            .into_iter()
            .map(|(path, stats, counts)| GroupRow {
                path: path.to_owned(),
                percent: percent(selection.measure(&stats), selection.measure(&total)),
                detail: detailed.then(|| GroupDetail {
                    stats,
                    languages: rank_languages(counts.into_iter(), selection, true).0,
                }),
            })
            .collect();
        Report::new(
            selection.unit,
            Breakdown::Directories { depth, rows },
            detailed.then(|| Summary::new(scan, total)),
        )
    }

    /// A report of `breakdown` in `unit`, with `detail`, and none of the
    /// sections `run` adds.
    fn new(unit: Unit, breakdown: Breakdown, detail: Option<Summary>) -> Report {
        Report {
            unit,
            breakdown,
            detail,
            activity: None,
            git: None,
            projects: None,
        }
    }
}

impl Summary {
    /// The summary of `scan`, whose covered files add up to `total`.
    fn new(scan: &Scan, total: Stats) -> Summary {
        Summary {
            total,
            unrecognized_files: scan.unrecognized,
            skipped: scan.skipped,
            warnings: scan.warnings.clone(),
        }
    }
}

/// Rank the languages of `counts`, merging each one's groups, as rows with
/// shares of their total, which is returned too.
fn rank_languages<'c>(
    counts: impl Iterator<Item = &'c Count>,
    selection: &Selection,
    detailed: bool,
) -> (Vec<Row>, Stats) {
    let mut languages: BTreeMap<&str, (&'static Language, Stats)> = BTreeMap::new();
    for count in counts {
        let (_, stats) = languages
            .entry(count.language.name)
            .or_insert((count.language, Stats::default()));
        stats.add(count.stats);
    }
    let mut languages: Vec<_> = languages.into_values().collect();
    selection.rank(&mut languages, |(language, stats)| (stats, language.name));
    let total = sum(languages.iter().map(|(_, stats)| stats));
    let rows = languages
        .into_iter()
        .map(|(language, stats)| Row {
            name: language.name,
            percent: percent(selection.measure(&stats), selection.measure(&total)),
            detail: detailed.then_some(RowDetail {
                kind: language.kind,
                stats,
            }),
        })
        .collect();
    (rows, total)
}

/// Add up `stats`.
fn sum<'s>(stats: impl Iterator<Item = &'s Stats>) -> Stats {
    let mut total = Stats::default();
    for stats in stats {
        total.add(*stats);
    }
    total
}

/// `part` as a percentage of `whole`, or 0 when `whole` is 0.
fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// One project's line in a report's projects.
#[derive(Debug, Serialize)]
pub struct ProjectRow {
    /// The project's directory below the root, `/`-separated, or `.` for
    /// the root itself.
    pub path: String,
    /// The ecosystem its manifest belongs to.
    pub ecosystem: Ecosystem,
    /// The tool that builds it, such as Cargo or pnpm.
    pub build_tool: String,
    /// Its framework, when its dependencies name one brx knows.
    pub framework: Option<String>,
    /// Its license, as its manifest or license file gives it.
    pub license: Option<String>,
    /// Its name, as its manifest gives it.
    pub name: Option<String>,
    /// The files that show it, present in a detailed report and written
    /// after `name`.
    #[serde(flatten)]
    pub detail: Option<ProjectDetail>,
}

/// What a detailed report adds to each project's row.
#[derive(Debug, Serialize)]
pub struct ProjectDetail {
    /// The file that identifies the project, relative to the root.
    pub manifest: String,
    /// The file each fact comes from, relative to the root.
    pub evidence: Evidence,
}

/// The file each of a project's facts comes from, relative to the root.
#[derive(Debug, Serialize)]
pub struct Evidence {
    /// Where the build tool comes from.
    pub build_tool: String,
    /// Where the framework comes from, if there is one.
    pub framework: Option<String>,
    /// Where the license comes from, if there is one.
    pub license: Option<String>,
    /// Where the name comes from, if there is one.
    pub name: Option<String>,
}

impl ProjectRow {
    /// The row for `project`, naming the files that show it when
    /// `detailed`.
    pub fn new(project: &Project, detailed: bool) -> ProjectRow {
        let value = |fact: &Option<Fact>| fact.as_ref().map(|f| f.value.clone());
        let evidence = |fact: &Option<Fact>| fact.as_ref().map(|f| f.evidence.clone());
        ProjectRow {
            path: project.path.clone(),
            ecosystem: project.ecosystem,
            build_tool: project.build_tool.value.clone(),
            framework: value(&project.framework),
            license: value(&project.license),
            name: value(&project.name),
            detail: detailed.then(|| ProjectDetail {
                manifest: project.manifest.clone(),
                evidence: Evidence {
                    build_tool: project.build_tool.evidence.clone(),
                    framework: evidence(&project.framework),
                    license: evidence(&project.license),
                    name: evidence(&project.name),
                },
            }),
        }
    }
}

/// The directory names of a repository's `path` in its workspace: none for
/// `.`, the workspace itself, which so comes before what it holds.
fn names(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| *name != ".")
}

/// One repository's line in a workspace overview.
#[derive(Debug, Serialize)]
pub struct RepositoryRow {
    /// The repository's directory in the workspace, `/`-separated.
    pub path: String,
    /// Share of the overview's total, in its unit, from 0 to 100.
    pub percent: f64,
    /// The language with the largest share, if anything was counted.
    pub language: Option<&'static str>,
    /// The repository's total in the overview's unit.
    pub total: u64,
    /// The day of the latest commit, as `YYYY-MM-DD` in UTC, if git knows one.
    pub last_commit: Option<String>,
    /// The rest of what is known about the repository, present in a
    /// detailed overview and written after `last_commit`.
    #[serde(flatten)]
    pub detail: Option<GroupDetail>,
}

/// An overview of the repositories in a workspace.
#[derive(Debug)]
pub struct Overview {
    /// What shares and totals are measured in.
    pub unit: Unit,
    /// The repositories, in the order asked for.
    pub repositories: Vec<RepositoryRow>,
    /// The languages of all the repositories together, ranked, with their
    /// shares of the counts summed across them.
    pub languages: Vec<Row>,
    /// Whether something could not be read, a repository or anything in
    /// one, so that the totals lack it.
    pub partial: bool,
    /// What is known about the repositories as a whole, in a detailed
    /// overview.
    pub detail: Option<Summary>,
}

impl Overview {
    /// The overview of `repositories`, each given as its path in the
    /// workspace, its scan and the day of its last commit, in `order`, and
    /// with what `selection` covers in all of them summed up. With
    /// `detailed`, keep each one's totals and languages, and what is known
    /// about all of them, `warnings` included, alongside.
    pub fn new<'s>(
        repositories: impl IntoIterator<Item = (String, &'s Scan, Option<String>)>,
        selection: &Selection,
        order: Sort,
        partial: bool,
        warnings: Vec<Warning>,
        detailed: bool,
    ) -> Overview {
        let (mut rows, mut counts) = (Vec::new(), Vec::new());
        let (mut unrecognized, mut skipped) = (0, Skipped::default());
        for (path, scan, last_commit) in repositories {
            let (languages, stats) =
                rank_languages(selection.covered(&scan.counts), selection, true);
            rows.push(RepositoryRow {
                path,
                // Known once every repository is.
                percent: 0.0,
                language: languages.first().map(|row| row.name),
                total: selection.measure(&stats),
                last_commit,
                detail: detailed.then_some(GroupDetail { stats, languages }),
            });
            counts.extend(selection.covered(&scan.counts));
            unrecognized += scan.unrecognized;
            skipped.merge(scan.skipped);
        }
        let (languages, total) = rank_languages(counts.into_iter(), selection, detailed);
        for row in &mut rows {
            row.percent = percent(row.total, selection.measure(&total));
        }
        let by_path = |a: &RepositoryRow, b: &RepositoryRow| names(&a.path).cmp(names(&b.path));
        rows.sort_by(|a, b| match order {
            Sort::Path => by_path(a, b),
            Sort::Total => b.total.cmp(&a.total).then_with(|| by_path(a, b)),
            // A repository without commits, `None`, goes last.
            Sort::LastCommit => b
                .last_commit
                .cmp(&a.last_commit)
                .then_with(|| by_path(a, b)),
        });
        Overview {
            unit: selection.unit,
            repositories: rows,
            languages,
            partial,
            detail: detailed.then_some(Summary {
                total,
                unrecognized_files: unrecognized,
                skipped,
                warnings,
            }),
        }
    }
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
            unrecognized: 2,
            ..Scan::default()
        }
    }

    fn by(unit: Unit) -> Selection {
        Selection {
            unit,
            ..Selection::default()
        }
    }

    fn names(report: &Report) -> Vec<String> {
        match &report.breakdown {
            Breakdown::Languages(rows) => rows.iter().map(|row| row.name.to_owned()).collect(),
            Breakdown::Directories { rows, .. } => rows.iter().map(|r| r.path.clone()).collect(),
        }
    }

    fn shares(report: &Report) -> Vec<f64> {
        match &report.breakdown {
            Breakdown::Languages(rows) => rows.iter().map(|row| row.percent).collect(),
            Breakdown::Directories { rows, .. } => rows.iter().map(|row| row.percent).collect(),
        }
    }

    #[test]
    fn ranks_by_the_unit_then_by_name() {
        let counts = vec![
            count(".", "Rust", 1, 3),
            count(".", "Python", 1, 5),
            count(".", "Go", 3, 3),
            count(".", "C", 1, 3),
        ];
        let scan = scan(counts);
        let ranked = |unit| names(&Report::languages(&scan, &by(unit), false));
        assert_eq!(ranked(Unit::Lines), ["Python", "C", "Go", "Rust"]);
        assert_eq!(ranked(Unit::Files), ["Go", "C", "Python", "Rust"]);
    }

    #[test]
    fn merges_a_language_across_groups() {
        let scan = scan(vec![count("a", "Rust", 1, 1), count("b", "Rust", 1, 3)]);
        let report = Report::languages(&scan, &by(Unit::Lines), true);
        let Breakdown::Languages(rows) = &report.breakdown else {
            panic!("{report:?}");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].detail.as_ref().unwrap().stats.lines, 4);
    }

    #[test]
    fn shares_and_totals_cover_the_selection_only() {
        let scan = scan(vec![
            count(".", "Rust", 1, 3),
            count(".", "HTML", 1, 1),
            count(".", "Markdown", 1, 50),
            count(".", "JSON", 1, 50),
        ]);
        let report = Report::languages(&scan, &by(Unit::Lines), true);
        assert_eq!(names(&report), ["Rust", "HTML"]);
        assert_eq!(shares(&report), [75.0, 25.0]);
        let summary = report.detail.unwrap();
        let total = summary.total;
        assert_eq!((total.files, total.lines, total.bytes), (2, 4, 40));
        assert_eq!(summary.unrecognized_files, 2);

        let all = Selection {
            all_languages: true,
            ..Selection::default()
        };
        let report = Report::languages(&scan, &all, false);
        assert_eq!(names(&report), ["JSON", "Markdown", "Rust", "HTML"]);

        let only = Selection {
            languages: vec![language::named("JSON").unwrap()],
            ..Selection::default()
        };
        assert_eq!(names(&Report::languages(&scan, &only, false)), ["JSON"]);
    }

    #[test]
    fn a_detectable_override_decides_over_the_kind() {
        let mut markdown = count(".", "Markdown", 1, 1);
        markdown.code = true;
        let mut rust = count(".", "Rust", 1, 1);
        rust.code = false;
        let report = Report::languages(&scan(vec![markdown, rust]), &by(Unit::Lines), false);
        assert_eq!(names(&report), ["Markdown"]);
    }

    #[test]
    fn detail_is_kept_only_when_asked_for() {
        let scan = scan(vec![count(".", "Rust", 1, 3)]);
        let plain = Report::languages(&scan, &by(Unit::Lines), false);
        assert!(plain.detail.is_none());
        let detailed = Report::languages(&scan, &by(Unit::Lines), true);
        assert!(detailed.detail.is_some());
    }

    #[test]
    fn directories_rank_their_groups_and_add_up_to_the_languages() {
        let scan = scan(vec![
            count(".", "Rust", 1, 1),
            count("a", "Rust", 1, 1),
            count("b", "Python", 2, 1),
            count("b", "Markdown", 1, 9),
            count("c", "Rust", 1, 2),
        ]);
        for unit in [Unit::Lines, Unit::Bytes, Unit::Files] {
            let report = Report::directories(&scan, &by(unit), 1, true);
            let languages = Report::languages(&scan, &by(unit), true);
            let total = |report: &Report| report.detail.as_ref().unwrap().total;
            assert_eq!(total(&report), total(&languages), "{unit:?}");
        }
        let report = Report::directories(&scan, &by(Unit::Lines), 1, true);
        // A tie between ".", "a" and "b" goes in name order.
        assert_eq!(names(&report), ["c", ".", "a", "b"]);
        assert_eq!(shares(&report), [40.0, 20.0, 20.0, 20.0]);
        let report = Report::directories(&scan, &by(Unit::Files), 1, false);
        assert_eq!(names(&report), ["b", ".", "a", "c"]);
    }

    /// The overview of `repositories`, each its path, scan and the day of
    /// its last commit, by path and in lines.
    fn overview(repositories: &[(&str, Scan, Option<&str>)], order: Sort) -> Overview {
        let listed = repositories
            .iter()
            .map(|(path, scan, day)| ((*path).to_owned(), scan, day.map(str::to_owned)));
        Overview::new(listed, &by(Unit::Lines), order, false, Vec::new(), true)
    }

    #[test]
    fn a_repository_row_leads_with_its_largest_language() {
        let scan = scan(vec![count(".", "Rust", 1, 1), count(".", "Python", 1, 3)]);
        let overview = overview(
            &[("a", scan, None), ("b", Scan::default(), None)],
            Sort::Path,
        );
        let rows = &overview.repositories;
        assert_eq!((rows[0].language, rows[0].total), (Some("Python"), 4));
        assert_eq!((rows[1].language, rows[1].total), (None, 0));
    }

    #[test]
    fn an_overview_shares_the_counts_summed_across_its_repositories() {
        // Each small repository is mostly Python, but the workspace is
        // mostly Rust, as averaging their shares would not tell.
        let small = || scan(vec![count(".", "Python", 1, 3), count(".", "Rust", 1, 1)]);
        let large = scan(vec![
            count(".", "Rust", 1, 12),
            count(".", "Markdown", 1, 99),
        ]);
        let overview = overview(
            &[
                ("a", small(), None),
                ("b", small(), None),
                ("c", large, None),
            ],
            Sort::Path,
        );
        let languages: Vec<_> = overview
            .languages
            .iter()
            .map(|row| (row.name, row.percent))
            .collect();
        assert_eq!(languages, [("Rust", 70.0), ("Python", 30.0)]);
        let shares: Vec<_> = overview.repositories.iter().map(|r| r.percent).collect();
        assert_eq!(shares, [20.0, 20.0, 60.0]);
        let summary = overview.detail.unwrap();
        assert_eq!(summary.total.lines, 20);
        assert_eq!(summary.unrecognized_files, 6);
    }

    #[test]
    fn an_overview_sorts_by_path_total_or_last_commit() {
        let lines = |n| scan(vec![count(".", "Rust", 1, n)]);
        let repositories = [
            ("b", lines(1), Some("2026-01-01")),
            ("a-z", lines(5), None),
            ("a/z", lines(5), Some("2026-12-01")),
            ("c", lines(9), Some("2026-12-01")),
            (".", lines(0), None),
        ];
        let order = |order| {
            let overview = overview(&repositories, order);
            let paths = overview.repositories.iter().map(|r| r.path.clone());
            paths.collect::<Vec<_>>()
        };
        // A directory's repositories come before its siblings'.
        assert_eq!(order(Sort::Path), [".", "a/z", "a-z", "b", "c"]);
        assert_eq!(order(Sort::Total), ["c", "a/z", "a-z", "b", "."]);
        assert_eq!(order(Sort::LastCommit), ["a/z", "c", "b", ".", "a-z"]);
    }

    #[test]
    fn an_overview_of_nothing_has_no_shares() {
        let overview = overview(&[], Sort::Path);
        assert!(overview.repositories.is_empty() && overview.languages.is_empty());
        assert_eq!(overview.detail.unwrap().total, Stats::default());
    }

    #[test]
    fn percent_of_nothing_is_zero() {
        assert_eq!(percent(0, 0), 0.0);
        assert_eq!(percent(1, 4), 25.0);
    }
}
