//! Turning a scan into a ranked breakdown and printing it.

use std::io::{self, Write};

use serde::Serialize;

use crate::language::Kind;
use crate::scan::{Scan, Stats};

/// One language's line in the breakdown.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The language's display name.
    pub name: &'static str,
    /// The language's category.
    pub kind: Kind,
    /// The language's totals, written as `files`, `lines` and `bytes`.
    #[serde(flatten)]
    pub stats: Stats,
    /// Share of the total lines, from 0 to 100.
    pub percent: f64,
}

/// The ranked breakdown of a scan.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Code languages, largest first.
    pub languages: Vec<Row>,
    /// Totals across `languages`.
    pub total: Stats,
    /// Files that matched no known language.
    pub unrecognized_files: u64,
}

impl Report {
    /// Rank the code languages in `scan` by lines, largest first, with ties
    /// in name order.
    pub fn new(scan: &Scan) -> Report {
        let included: Vec<_> = scan
            .languages
            .iter()
            .filter(|(language, _)| language.kind.is_code())
            .collect();

        let mut total = Stats::default();
        for (_, stats) in &included {
            total.add(*stats);
        }

        let mut languages: Vec<Row> = included
            .into_iter()
            .map(|(language, stats)| Row {
                name: language.name,
                kind: language.kind,
                stats: *stats,
                percent: percent(stats.lines, total.lines),
            })
            .collect();
        languages.sort_by(|a, b| {
            b.stats
                .lines
                .cmp(&a.stats.lines)
                .then_with(|| a.name.cmp(b.name))
        });

        Report {
            languages,
            total,
            unrecognized_files: scan.unrecognized,
        }
    }
}

/// `part` as a percentage of `whole`, or 0 when `whole` is 0.
fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// Width, in characters, of the bar drawn for a 100% share.
const BAR_WIDTH: usize = 24;

/// Print each language's share, one per line, largest first, or say why
/// there are no shares to print.
pub fn write_list(report: &Report, out: &mut impl Write) -> io::Result<()> {
    if report.languages.is_empty() {
        return writeln!(out, "No recognized source files.");
    }
    if report.total.lines == 0 {
        return writeln!(out, "Every recognized source file is empty.");
    }
    let name_width = report
        .languages
        .iter()
        .map(|row| row.name.chars().count())
        .max()
        .unwrap_or(0);
    for row in &report.languages {
        let line = format!(
            "{:<name_width$}  {:>5.1}%  {}",
            row.name,
            row.percent,
            bar(row.percent)
        );
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

/// Draw a share as a bar of block characters, in eighths of a cell.
fn bar(percent: f64) -> String {
    const PARTIAL: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let eighths = (percent.clamp(0.0, 100.0) / 100.0 * (BAR_WIDTH * 8) as f64).round() as usize;
    let (full, rest) = (eighths / 8, eighths % 8);
    let mut bar = "█".repeat(full);
    if rest > 0 {
        bar.push(PARTIAL[rest]);
    }
    if bar.is_empty() && percent > 0.0 {
        // Keep a sliver visible so no counted language looks absent.
        bar.push('▏');
    }
    bar
}

/// Print the report as pretty JSON.
pub fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report)?;
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::{LANGUAGES, Language};

    /// A scan result for `name` with one file of `lines` lines.
    fn found(name: &str, lines: u64) -> (&'static Language, Stats) {
        let language = LANGUAGES.iter().find(|l| l.name == name).unwrap();
        let stats = Stats {
            files: 1,
            lines,
            bytes: lines * 10,
        };
        (language, stats)
    }

    fn report(languages: Vec<(&'static Language, Stats)>) -> Report {
        Report::new(&Scan {
            languages,
            unrecognized: 2,
            warnings: Vec::new(),
        })
    }

    fn list(report: &Report) -> String {
        let mut out = Vec::new();
        write_list(report, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn ranks_by_lines_then_by_name() {
        let report = report(vec![
            found("Rust", 3),
            found("Python", 5),
            found("Go", 3),
            found("C", 3),
        ]);
        let names: Vec<_> = report.languages.iter().map(|row| row.name).collect();
        assert_eq!(names, ["Python", "C", "Go", "Rust"]);
    }

    #[test]
    fn shares_and_totals_cover_code_only() {
        let report = report(vec![
            found("Rust", 3),
            found("HTML", 1),
            found("Markdown", 50),
            found("JSON", 50),
        ]);
        let shares: Vec<_> = report
            .languages
            .iter()
            .map(|row| (row.name, row.percent))
            .collect();
        assert_eq!(shares, [("Rust", 75.0), ("HTML", 25.0)]);
        let total = report.total;
        assert_eq!((total.files, total.lines, total.bytes), (2, 4, 40));
        assert_eq!(report.unrecognized_files, 2);
    }

    #[test]
    fn list_aligns_names_and_draws_bars() {
        let report = report(vec![found("Rust", 1), found("Python", 3)]);
        let half_bar = "█".repeat(BAR_WIDTH / 4);
        assert_eq!(
            list(&report),
            format!("Python   75.0%  {half_bar}{half_bar}{half_bar}\nRust     25.0%  {half_bar}\n")
        );
    }

    #[test]
    fn list_explains_a_breakdown_with_no_shares() {
        assert_eq!(
            list(&report(vec![found("Markdown", 9)])),
            "No recognized source files.\n"
        );
        assert_eq!(
            list(&report(vec![found("Rust", 0)])),
            "Every recognized source file is empty.\n"
        );
    }

    #[test]
    fn percent_of_nothing_is_zero() {
        assert_eq!(percent(0, 0), 0.0);
        assert_eq!(percent(1, 4), 25.0);
    }

    #[test]
    fn bars_scale_and_never_vanish() {
        assert_eq!(bar(100.0), "█".repeat(BAR_WIDTH));
        assert_eq!(bar(50.0), "█".repeat(BAR_WIDTH / 2));
        assert_eq!(bar(0.1), "▏");
        assert_eq!(bar(0.0), "");
    }
}
