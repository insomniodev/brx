//! Printing reports as JSON, in a shape that names its version.

use std::io::{self, Write};

use serde::Serialize;

use super::compare::{ChangeBreakdown, ChangeRow, DeltaDetail, FileSummary, GroupChangeRow};
use super::{Breakdown, Delta, GroupRow, Overview, ProjectRow, Report, RepositoryRow, Row};
use super::{Summary, Trend, TrendPoint};
use crate::cli::Unit;
use crate::git::{Activity, GitSummary, Reference};
use crate::scan::Warning;

/// The version of the shape `brx` writes.
const SCHEMA_VERSION: u32 = 1;

/// What every document starts with.
#[derive(Serialize)]
struct Header {
    /// The version of the shape.
    schema_version: u32,
    /// What the document reports on: `languages`, `directories`,
    /// `repositories`, `comparison` or `trend`.
    report: &'static str,
    /// What shares and totals are measured in.
    unit: Unit,
}

/// A breakdown by language or directory.
#[derive(Serialize)]
struct Document<'r> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// How many levels below the root a directory reaches, for directories.
    #[serde(skip_serializing_if = "Option::is_none")]
    depth: Option<usize>,
    /// The languages, for a breakdown by language.
    #[serde(skip_serializing_if = "Option::is_none")]
    languages: Option<&'r [Row]>,
    /// The directories, for a breakdown by directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    directories: Option<&'r [GroupRow]>,
    /// Recent work on the directory, when asked for and git can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<&'r Activity>,
    /// What git says about the repository, when asked for and git can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    git: Option<&'r GitSummary>,
    /// The projects found, when asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    projects: Option<&'r [ProjectRow]>,
    /// What a detailed report adds, written last.
    #[serde(flatten)]
    detail: Option<&'r Summary>,
}

/// A workspace overview.
#[derive(Serialize)]
struct OverviewDocument<'o> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// The repositories.
    repositories: &'o [RepositoryRow],
    /// The languages of all the repositories together.
    languages: &'o [Row],
    /// Whether something could not be read, so that the totals lack it.
    partial: bool,
    /// What a detailed overview adds, written last.
    #[serde(flatten)]
    detail: Option<&'o Summary>,
}

/// What changed since a commit, by language or directory.
#[derive(Serialize)]
struct DeltaDocument<'d> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// The commit compared with.
    reference: &'d Reference,
    /// How many levels below the root a directory reaches, for directories.
    #[serde(skip_serializing_if = "Option::is_none")]
    depth: Option<usize>,
    /// The languages, for a comparison by language.
    #[serde(skip_serializing_if = "Option::is_none")]
    languages: Option<&'d [ChangeRow]>,
    /// The directories, for a comparison by directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    directories: Option<&'d [GroupChangeRow]>,
    /// How much the rows grew in all.
    change: i64,
    /// How many covered files changed, by how.
    files: FileSummary,
    /// What a detailed comparison adds, written last.
    #[serde(flatten)]
    detail: Option<&'d DeltaDetail>,
}

/// The totals at several commits and now.
#[derive(Serialize)]
struct TrendDocument<'t> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// The commits, then the directory as it is now.
    points: &'t [TrendPoint],
    /// Problems that left something out, in a detailed trend.
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<&'t [Warning]>,
}

/// Print the report as pretty JSON.
pub fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    let (kind, depth, languages, directories) = match &report.breakdown {
        Breakdown::Languages(rows) => ("languages", None, Some(&rows[..]), None),
        Breakdown::Directories { depth, rows } => {
            ("directories", Some(*depth), None, Some(&rows[..]))
        }
    };
    let document = Document {
        header: header(kind, report.unit),
        depth,
        languages,
        directories,
        activity: report.activity.as_ref(),
        git: report.git.as_ref(),
        projects: report.projects.as_deref(),
        detail: report.detail.as_ref(),
    };
    write(&document, out)
}

/// Print the workspace overview as pretty JSON.
pub fn write_overview_json(overview: &Overview, out: &mut impl Write) -> io::Result<()> {
    let document = OverviewDocument {
        header: header("repositories", overview.unit),
        repositories: &overview.repositories,
        languages: &overview.languages,
        partial: overview.partial,
        detail: overview.detail.as_ref(),
    };
    write(&document, out)
}

/// Print the comparison as pretty JSON.
pub fn write_delta_json(delta: &Delta, out: &mut impl Write) -> io::Result<()> {
    let (depth, languages, directories) = match &delta.breakdown {
        ChangeBreakdown::Languages(rows) => (None, Some(&rows[..]), None),
        ChangeBreakdown::Directories { depth, rows } => (Some(*depth), None, Some(&rows[..])),
    };
    let document = DeltaDocument {
        header: header("comparison", delta.unit),
        reference: &delta.reference,
        depth,
        languages,
        directories,
        change: delta.change,
        files: delta.files,
        detail: delta.detail.as_ref(),
    };
    write(&document, out)
}

/// Print the trend as pretty JSON.
pub fn write_trend_json(trend: &Trend, out: &mut impl Write) -> io::Result<()> {
    let document = TrendDocument {
        header: header("trend", trend.unit),
        points: &trend.points,
        warnings: trend.warnings.as_deref(),
    };
    write(&document, out)
}

/// The start of a document reporting on `report` in `unit`.
fn header(report: &'static str, unit: Unit) -> Header {
    Header {
        schema_version: SCHEMA_VERSION,
        report,
        unit,
    }
}

/// Print `document` as pretty JSON and end the line.
fn write(document: &impl Serialize, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, document)?;
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::cli::Sort;
    use crate::compare::{Comparison, FileChange, FileCount};
    use crate::git::Changes;
    use crate::language;
    use crate::project::{Ecosystem, Fact, Project};
    use crate::report::Selection;
    use crate::scan::{Count, Scan, Stats};

    /// A scan of one Rust file of three lines and one HTML file of one, and
    /// two unrecognized files.
    fn scan() -> Scan {
        let count = |name: &str, lines| {
            let language = language::named(name).unwrap();
            Count {
                group: String::from("."),
                language,
                code: true,
                stats: Stats {
                    files: 1,
                    lines,
                    bytes: lines * 10,
                },
            }
        };
        Scan {
            counts: vec![count("HTML", 1), count("Rust", 3)],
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

    fn json(report: &Report) -> Value {
        let mut out = Vec::new();
        write_json(report, &mut out).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn json_names_its_schema_report_and_unit() {
        let plain = Report::languages(&scan(), &by(Unit::Files), false);
        let expected = json!({
            "schema_version": 1,
            "report": "languages",
            "unit": "files",
            "languages": [
                { "name": "HTML", "percent": 50.0 },
                { "name": "Rust", "percent": 50.0 }
            ]
        });
        assert_eq!(json(&plain), expected);

        let detailed = Report::languages(&scan(), &by(Unit::Lines), true);
        let detailed = json(&detailed);
        assert_eq!(detailed["unit"], "lines");
        assert_eq!(
            detailed["languages"],
            json!([
                { "name": "Rust", "percent": 75.0, "kind": "programming",
                  "files": 1, "lines": 3, "bytes": 30 },
                { "name": "HTML", "percent": 25.0, "kind": "markup",
                  "files": 1, "lines": 1, "bytes": 10 }
            ])
        );
        assert_eq!(detailed["unrecognized_files"], 2);
        assert_eq!(
            detailed["total"],
            json!({ "files": 2, "lines": 4, "bytes": 40 })
        );
        assert_eq!(
            detailed["skipped_files"],
            json!({ "binary": 0, "generated": 0, "vendored": 0, "documentation": 0 })
        );
        assert_eq!(detailed["warnings"], json!([]));
    }

    #[test]
    fn json_writes_directories_with_their_depth() {
        let report = Report::directories(&scan(), &by(Unit::Lines), 2, true);
        let document = json(&report);
        assert_eq!(document["report"], "directories");
        assert_eq!(document["depth"], 2);
        assert!(document.get("languages").is_none(), "{document}");
        assert_eq!(
            document["directories"],
            json!([{
                "path": ".",
                "percent": 100.0,
                "files": 2,
                "lines": 4,
                "bytes": 40,
                "languages": [
                    { "name": "Rust", "percent": 75.0, "kind": "programming",
                      "files": 1, "lines": 3, "bytes": 30 },
                    { "name": "HTML", "percent": 25.0, "kind": "markup",
                      "files": 1, "lines": 1, "bytes": 10 }
                ]
            }])
        );
    }

    /// A Cargo project at the root, its license from a license file.
    fn project() -> Project {
        let fact = |value: &str, evidence: &str| Fact {
            value: value.to_owned(),
            evidence: evidence.to_owned(),
        };
        Project {
            path: String::from("."),
            ecosystem: Ecosystem::Cargo,
            manifest: String::from("Cargo.toml"),
            build_tool: fact("Cargo", "Cargo.toml"),
            name: Some(fact("brx", "Cargo.toml")),
            framework: None,
            license: Some(fact("MIT", "LICENSE")),
        }
    }

    #[test]
    fn projects_name_their_evidence_only_in_detail() {
        let mut report = Report::languages(&scan(), &by(Unit::Lines), false);
        report.projects = Some(vec![ProjectRow::new(&project(), false)]);
        let plain = json!([{
            "path": ".",
            "ecosystem": "cargo",
            "build_tool": "Cargo",
            "framework": null,
            "license": "MIT",
            "name": "brx"
        }]);
        assert_eq!(json(&report)["projects"], plain);

        report.projects = Some(vec![ProjectRow::new(&project(), true)]);
        let mut detailed = plain;
        detailed[0]["manifest"] = json!("Cargo.toml");
        detailed[0]["evidence"] = json!({
            "build_tool": "Cargo.toml",
            "framework": null,
            "license": "LICENSE",
            "name": "Cargo.toml"
        });
        assert_eq!(json(&report)["projects"], detailed);
    }

    #[test]
    fn json_writes_the_sections_a_report_holds() {
        let git = GitSummary {
            branch: None,
            head: None,
            shallow: false,
            commits: 0,
            contributors: 0,
            last_commit: None,
            changes: Changes::default(),
            untracked_files: 2,
        };
        let mut report = Report::languages(&scan(), &by(Unit::Lines), false);
        for section in ["activity", "git", "projects"] {
            assert!(json(&report).get(section).is_none(), "{section}");
        }
        report.git = Some(git);
        assert_eq!(
            json(&report)["git"],
            json!({
                "branch": null,
                "head": null,
                "shallow": false,
                "commits": 0,
                "contributors": 0,
                "last_commit": null,
                "changes": { "insertions": 0, "deletions": 0 },
                "untracked_files": 2
            })
        );
        report.projects = Some(Vec::new());
        assert_eq!(json(&report)["projects"], json!([]));
        report.activity = Some(Activity {
            daily_commits: vec![1, 0],
            weekly_commits: vec![0, 2],
        });
        assert_eq!(
            json(&report)["activity"],
            json!({ "daily_commits": [1, 0], "weekly_commits": [0, 2] })
        );
    }

    fn reference() -> Reference {
        Reference {
            name: String::from("v1"),
            commit: String::from("1a2b3c4d"),
            date: String::from("2026-11-28"),
        }
    }

    /// The comparison of `scan` with an earlier one that had the Rust file
    /// and a Python file of nine lines, since renamed.
    fn comparison() -> Comparison {
        let mut before = scan();
        before.counts.remove(0);
        let python = language::named("Python").unwrap();
        let stats = Stats {
            files: 1,
            lines: 9,
            bytes: 90,
        };
        before.counts.insert(
            0,
            Count {
                group: String::from("old"),
                language: python,
                code: true,
                stats,
            },
        );
        let html = language::named("HTML").unwrap();
        let count = |language, lines| FileCount {
            language,
            code: true,
            stats: Stats {
                files: 1,
                lines,
                bytes: lines * 10,
            },
        };
        Comparison {
            reference: reference(),
            before,
            after: scan(),
            changes: vec![
                FileChange {
                    path: String::from("index.html"),
                    previous_path: None,
                    before: None,
                    after: Some(count(html, 1)),
                },
                FileChange {
                    path: String::from("old/a.py"),
                    previous_path: None,
                    before: Some(count(python, 9)),
                    after: None,
                },
            ],
        }
    }

    fn delta_json(delta: &Delta) -> Value {
        let mut out = Vec::new();
        write_delta_json(delta, &mut out).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn a_comparison_names_its_reference_and_each_change() {
        let delta = Delta::new(&comparison(), &by(Unit::Lines), None, false);
        assert_eq!(
            delta_json(&delta),
            json!({
                "schema_version": 1,
                "report": "comparison",
                "unit": "lines",
                "reference": { "name": "v1", "commit": "1a2b3c4d", "date": "2026-11-28" },
                "languages": [
                    { "name": "Python", "change": -9 },
                    { "name": "HTML", "change": 1 },
                    { "name": "Rust", "change": 0 }
                ],
                "change": -8,
                "files": { "added": 1, "removed": 1, "modified": 0, "renamed": 0 }
            })
        );
    }

    #[test]
    fn a_detailed_comparison_adds_both_sides_and_the_files() {
        let delta = Delta::new(&comparison(), &by(Unit::Files), None, true);
        let document = delta_json(&delta);
        assert_eq!(document["change"], 0);
        assert_eq!(
            document["languages"][0],
            json!({
                "name": "HTML",
                "change": 1,
                "kind": "markup",
                "before": { "files": 0, "lines": 0, "bytes": 0 },
                "after": { "files": 1, "lines": 1, "bytes": 10 }
            })
        );
        assert_eq!(
            document["changed_files"],
            json!([
                { "path": "index.html", "status": "added", "previous_path": null,
                  "language": "HTML", "change": 1 },
                { "path": "old/a.py", "status": "removed", "previous_path": null,
                  "language": "Python", "change": -1 }
            ])
        );
        let skipped = json!({ "binary": 0, "generated": 0, "vendored": 0, "documentation": 0 });
        assert_eq!(
            document["before"],
            json!({
                "total": { "files": 2, "lines": 12, "bytes": 120 },
                "unrecognized_files": 2,
                "skipped_files": skipped
            })
        );
        assert_eq!(
            document["after"]["total"],
            json!({ "files": 2, "lines": 4, "bytes": 40 })
        );
        assert_eq!(document["warnings"], json!([]));
    }

    #[test]
    fn a_comparison_by_directory_writes_directories_with_their_depth() {
        let delta = Delta::new(&comparison(), &by(Unit::Lines), Some(1), true);
        let document = delta_json(&delta);
        assert_eq!(document["report"], "comparison");
        assert_eq!(document["depth"], 1);
        assert!(document.get("languages").is_none(), "{document}");
        assert_eq!(
            document["directories"],
            json!([
                {
                    "path": "old",
                    "change": -9,
                    "before": { "files": 1, "lines": 9, "bytes": 90 },
                    "after": { "files": 0, "lines": 0, "bytes": 0 },
                    "languages": [{
                        "name": "Python", "change": -9, "kind": "programming",
                        "before": { "files": 1, "lines": 9, "bytes": 90 },
                        "after": { "files": 0, "lines": 0, "bytes": 0 }
                    }]
                },
                {
                    "path": ".",
                    "change": 1,
                    "before": { "files": 1, "lines": 3, "bytes": 30 },
                    "after": { "files": 2, "lines": 4, "bytes": 40 },
                    "languages": [
                        { "name": "HTML", "change": 1, "kind": "markup",
                          "before": { "files": 0, "lines": 0, "bytes": 0 },
                          "after": { "files": 1, "lines": 1, "bytes": 10 } },
                        { "name": "Rust", "change": 0, "kind": "programming",
                          "before": { "files": 1, "lines": 3, "bytes": 30 },
                          "after": { "files": 1, "lines": 3, "bytes": 30 } }
                    ]
                }
            ])
        );
    }

    #[test]
    fn a_trend_writes_each_point() {
        let selection = by(Unit::Lines);
        let mut trend = Trend {
            unit: Unit::Lines,
            points: vec![
                TrendPoint::new(Some(reference()), &Scan::default(), &selection, false),
                TrendPoint::new(None, &scan(), &selection, false),
            ],
            warnings: None,
        };
        let json = |trend: &Trend| -> Value {
            let mut out = Vec::new();
            write_trend_json(trend, &mut out).unwrap();
            serde_json::from_slice(&out).unwrap()
        };
        assert_eq!(
            json(&trend),
            json!({
                "schema_version": 1,
                "report": "trend",
                "unit": "lines",
                "points": [
                    { "reference": "v1", "commit": "1a2b3c4d", "date": "2026-11-28",
                      "language": null, "total": 0 },
                    { "reference": null, "commit": null, "date": null,
                      "language": "Rust", "total": 4 }
                ]
            })
        );
        trend.points[1] = TrendPoint::new(None, &scan(), &selection, true);
        trend.warnings = Some(Vec::new());
        let detailed = json(&trend);
        assert_eq!(detailed["warnings"], json!([]));
        let now = &detailed["points"][1];
        assert_eq!(
            (&now["files"], &now["lines"], &now["bytes"]),
            (&json!(2), &json!(4), &json!(40))
        );
        assert_eq!(now["languages"][0]["name"], "Rust");
    }

    #[test]
    fn an_overview_writes_each_repository_and_all_of_them() {
        let selection = by(Unit::Lines);
        let listed = |detailed| {
            let empty = Scan::default();
            let repositories = [
                (String::from("a"), &scan(), Some(String::from("2026-12-01"))),
                (String::from("b/c"), &empty, None),
            ];
            let overview = Overview::new(
                repositories,
                &selection,
                Sort::Path,
                true,
                Vec::new(),
                detailed,
            );
            let mut out = Vec::new();
            write_overview_json(&overview, &mut out).unwrap();
            serde_json::from_slice::<Value>(&out).unwrap()
        };
        assert_eq!(
            listed(false),
            json!({
                "schema_version": 1,
                "report": "repositories",
                "unit": "lines",
                "repositories": [
                    { "path": "a", "percent": 100.0, "language": "Rust", "total": 4,
                      "last_commit": "2026-12-01" },
                    { "path": "b/c", "percent": 0.0, "language": null, "total": 0,
                      "last_commit": null }
                ],
                "languages": [
                    { "name": "Rust", "percent": 75.0 },
                    { "name": "HTML", "percent": 25.0 }
                ],
                "partial": true
            })
        );
        let detailed = listed(true);
        assert_eq!(
            detailed["repositories"][1],
            json!({ "path": "b/c", "percent": 0.0, "language": null, "total": 0,
                    "last_commit": null, "files": 0, "lines": 0, "bytes": 0,
                    "languages": [] })
        );
        assert_eq!(
            detailed["languages"][0],
            json!({ "name": "Rust", "percent": 75.0, "kind": "programming",
                    "files": 1, "lines": 3, "bytes": 30 })
        );
        assert_eq!(
            detailed["total"],
            json!({ "files": 2, "lines": 4, "bytes": 40 })
        );
        assert_eq!(detailed["unrecognized_files"], 2);
        assert_eq!(
            detailed["skipped_files"],
            json!({ "binary": 0, "generated": 0, "vendored": 0, "documentation": 0 })
        );
        assert_eq!(detailed["warnings"], json!([]));
    }
}
