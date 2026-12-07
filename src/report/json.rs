//! Printing reports as JSON, in the shape of brx 0.1 or the versioned one.

use std::io::{self, Write};

use serde::Serialize;

use super::{Breakdown, GroupRow, Report, RepositoryRow, Row, Summary, Workspace};
use crate::cli::Unit;
use crate::git::Activity;
use crate::scan::{Stats, Warning};

/// The version of the versioned shape `brx` writes.
const SCHEMA_VERSION: u32 = 1;

/// A report in the shape of brx 0.1, which only knew languages by lines.
#[derive(Serialize)]
struct Legacy<'r> {
    /// The languages.
    languages: &'r [Row],
    /// What a detailed report adds, written after `languages`.
    #[serde(flatten)]
    detail: Option<LegacySummary<'r>>,
}

/// What a detailed report adds in the shape of brx 0.1.
#[derive(Serialize)]
struct LegacySummary<'r> {
    /// Totals across the languages.
    total: Stats,
    /// Files that matched no known language.
    unrecognized_files: u64,
    /// Recent work on the directory, when git can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<&'r Activity>,
}

/// What every versioned document starts with.
#[derive(Serialize)]
struct Header {
    /// The version of the shape.
    schema_version: u32,
    /// What the document reports on: `languages`, `directories` or
    /// `repositories`.
    report: &'static str,
    /// What shares and totals are measured in.
    unit: Unit,
}

/// A breakdown in the versioned shape.
#[derive(Serialize)]
struct Versioned<'r> {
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
    /// What a detailed report adds, written last.
    #[serde(flatten)]
    detail: Option<&'r Summary>,
}

/// A workspace overview in the versioned shape.
#[derive(Serialize)]
struct VersionedWorkspace<'w> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// The repositories.
    repositories: &'w [RepositoryRow],
    /// Problems that left something out, in a detailed overview.
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<&'w [Warning]>,
}

/// Print the report as pretty JSON: in the shape of brx 0.1 when `legacy`
/// is asked for and the report is one brx 0.1 could make, a breakdown by
/// language in lines, and in the versioned shape otherwise.
pub fn write_json(report: &Report, legacy: bool, out: &mut impl Write) -> io::Result<()> {
    match (&report.breakdown, report.unit) {
        (Breakdown::Languages(languages), Unit::Lines) if legacy => {
            let detail = report.detail.as_ref().map(|summary| LegacySummary {
                total: summary.total,
                unrecognized_files: summary.unrecognized_files,
                activity: summary.activity.as_ref(),
            });
            write(&Legacy { languages, detail }, out)
        }
        (breakdown, unit) => {
            let (kind, depth, languages, directories) = match breakdown {
                Breakdown::Languages(rows) => ("languages", None, Some(&rows[..]), None),
                Breakdown::Directories { depth, rows } => {
                    ("directories", Some(*depth), None, Some(&rows[..]))
                }
            };
            let document = Versioned {
                header: header(kind, unit),
                depth,
                languages,
                directories,
                detail: report.detail.as_ref(),
            };
            write(&document, out)
        }
    }
}

/// Print the workspace overview as pretty JSON in the versioned shape.
pub fn write_workspace_json(workspace: &Workspace, out: &mut impl Write) -> io::Result<()> {
    let document = VersionedWorkspace {
        header: header("repositories", workspace.unit),
        repositories: &workspace.repositories,
        warnings: workspace.warnings.as_deref(),
    };
    write(&document, out)
}

/// The start of a versioned document reporting on `report` in `unit`.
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
    use crate::language;
    use crate::report::Selection;
    use crate::scan::{Count, Scan};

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

    fn json(report: &Report, legacy: bool) -> Value {
        let mut out = Vec::new();
        write_json(report, legacy, &mut out).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn legacy_json_keeps_the_shape_of_brx_0_1() {
        let plain = Report::languages(&scan(), &by(Unit::Lines), false);
        assert_eq!(
            json(&plain, true),
            json!({
                "languages": [
                    { "name": "Rust", "percent": 75.0 },
                    { "name": "HTML", "percent": 25.0 }
                ]
            })
        );
        let detailed = Report::languages(&scan(), &by(Unit::Lines), true);
        assert_eq!(
            json(&detailed, true),
            json!({
                "languages": [
                    {
                        "name": "Rust",
                        "percent": 75.0,
                        "kind": "programming",
                        "files": 1,
                        "lines": 3,
                        "bytes": 30
                    },
                    {
                        "name": "HTML",
                        "percent": 25.0,
                        "kind": "markup",
                        "files": 1,
                        "lines": 1,
                        "bytes": 10
                    }
                ],
                "total": { "files": 2, "lines": 4, "bytes": 40 },
                "unrecognized_files": 2
            })
        );
    }

    #[test]
    fn legacy_json_writes_activity_only_when_known() {
        let mut report = Report::languages(&scan(), &by(Unit::Lines), true);
        assert!(json(&report, true).get("activity").is_none());
        report.detail.as_mut().unwrap().activity = Some(Activity {
            daily_commits: vec![1, 0],
            weekly_commits: vec![0, 2],
        });
        assert_eq!(
            json(&report, true)["activity"],
            json!({ "daily_commits": [1, 0], "weekly_commits": [0, 2] })
        );
    }

    #[test]
    fn versioned_json_names_its_schema_report_and_unit() {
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
        assert_eq!(json(&plain, false), expected);
        // Legacy is only for what brx 0.1 could make.
        assert_eq!(json(&plain, true), expected);

        let detailed = Report::languages(&scan(), &by(Unit::Lines), true);
        let detailed = json(&detailed, false);
        assert_eq!(detailed["unit"], "lines");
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
    fn versioned_json_writes_directories_with_their_depth() {
        let report = Report::directories(&scan(), &by(Unit::Lines), 2, true);
        let document = json(&report, true);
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

    #[test]
    fn workspace_json_writes_each_repository() {
        let selection = by(Unit::Lines);
        let workspace = Workspace {
            unit: Unit::Lines,
            repositories: vec![
                RepositoryRow::new(
                    "a".into(),
                    &scan(),
                    Some("2026-12-01".into()),
                    &selection,
                    false,
                ),
                RepositoryRow::new("b".into(), &Scan::default(), None, &selection, false),
            ],
            warnings: None,
        };
        let mut out = Vec::new();
        write_workspace_json(&workspace, &mut out).unwrap();
        let document: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            document,
            json!({
                "schema_version": 1,
                "report": "repositories",
                "unit": "lines",
                "repositories": [
                    { "path": "a", "language": "Rust", "total": 4, "last_commit": "2026-12-01" },
                    { "path": "b", "language": null, "total": 0, "last_commit": null }
                ]
            })
        );
    }
}
