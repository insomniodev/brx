//! Printing reports as JSON, in a shape that names its version.

use std::io::{self, Write};

use serde::Serialize;

use super::{Breakdown, GroupRow, ProjectRow, Report, RepositoryRow, Row, Summary, Workspace};
use crate::cli::Unit;
use crate::git::{Activity, GitSummary};
use crate::scan::Warning;

/// The version of the shape `brx` writes.
const SCHEMA_VERSION: u32 = 1;

/// What every document starts with.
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
struct WorkspaceDocument<'w> {
    /// What it is and what it measures.
    #[serde(flatten)]
    header: Header,
    /// The repositories.
    repositories: &'w [RepositoryRow],
    /// Problems that left something out, in a detailed overview.
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<&'w [Warning]>,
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
pub fn write_workspace_json(workspace: &Workspace, out: &mut impl Write) -> io::Result<()> {
    let document = WorkspaceDocument {
        header: header("repositories", workspace.unit),
        repositories: &workspace.repositories,
        warnings: workspace.warnings.as_deref(),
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
