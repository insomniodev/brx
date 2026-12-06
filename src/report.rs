//! Turning a scan into a ranked breakdown and printing it.

use std::io::{self, Write};

use serde::Serialize;

use crate::activity::Activity;
use crate::language::Kind;
use crate::scan::{Scan, Stats};

/// One language's line in the breakdown.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The language's display name.
    pub name: &'static str,
    /// Share of the total lines, from 0 to 100.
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

/// The ranked breakdown of a scan.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Code languages, largest first.
    pub languages: Vec<Row>,
    /// What is known about the scan as a whole, present in a detailed report
    /// and written after `languages`.
    #[serde(flatten)]
    pub detail: Option<Summary>,
}

/// What a detailed report adds about the scan as a whole.
#[derive(Debug, Serialize)]
pub struct Summary {
    /// Totals across the report's languages.
    pub total: Stats,
    /// Files that matched no known language.
    pub unrecognized_files: u64,
    /// Recent work on the directory, when git could tell. `Report::new`
    /// leaves it out: the scan does not know it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
}

impl Report {
    /// Rank the code languages in `scan` by lines, largest first, with ties
    /// in name order. With `detailed`, keep everything else known about
    /// them, and about the scan, alongside.
    pub fn new(scan: &Scan, detailed: bool) -> Report {
        let mut included: Vec<_> = scan
            .languages
            .iter()
            .filter(|(language, _)| language.kind.is_code())
            .collect();
        included.sort_by(|(a, a_stats), (b, b_stats)| {
            b_stats
                .lines
                .cmp(&a_stats.lines)
                .then_with(|| a.name.cmp(b.name))
        });

        let mut total = Stats::default();
        for (_, stats) in &included {
            total.add(*stats);
        }

        let languages = included
            .into_iter()
            .map(|(language, stats)| Row {
                name: language.name,
                percent: percent(stats.lines, total.lines),
                detail: detailed.then_some(RowDetail {
                    kind: language.kind,
                    stats: *stats,
                }),
            })
            .collect();

        Report {
            languages,
            detail: detailed.then_some(Summary {
                total,
                unrecognized_files: scan.unrecognized,
                activity: None,
            }),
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

/// Print the report for a terminal: each language's share, then the recent
/// activity when the report holds it.
pub fn write_text(report: &Report, out: &mut impl Write) -> io::Result<()> {
    write_shares(report, out)?;
    let activity = report.detail.as_ref().and_then(|d| d.activity.as_ref());
    if let Some(activity) = activity {
        writeln!(out)?;
        write_activity(activity, name_width(report), out)?;
    }
    Ok(())
}

/// Width, in characters, of the longest language name in the report.
fn name_width(report: &Report) -> usize {
    let names = report.languages.iter();
    names.map(|row| row.name.chars().count()).max().unwrap_or(0)
}

/// Print each language's share, one per line, largest first, with its
/// files and lines after the bar when the report is detailed, or say why
/// there are no shares to print.
fn write_shares(report: &Report, out: &mut impl Write) -> io::Result<()> {
    if report.languages.is_empty() {
        return writeln!(out, "No recognized source files.");
    }
    // Any line counted gives some language a share above zero.
    if report.languages.iter().all(|row| row.percent == 0.0) {
        return writeln!(out, "Every recognized source file is empty.");
    }
    let width = |cell: &dyn Fn(&Row) -> usize| report.languages.iter().map(cell).max().unwrap_or(0);
    let name_width = name_width(report);
    let stat_width = |stat: fn(&Stats) -> u64| {
        width(&|row| {
            row.detail
                .as_ref()
                .map_or(0, |d| grouped(stat(&d.stats)).len())
        })
    };
    let files_width = stat_width(|stats| stats.files);
    let lines_width = stat_width(|stats| stats.lines);
    for row in &report.languages {
        let mut line = format!(
            "{:<name_width$}  {:>5.1}%  {:<BAR_WIDTH$}",
            row.name,
            row.percent,
            bar(row.percent)
        );
        if let Some(detail) = &row.detail {
            line += &format!(
                "  {}  {}",
                count(detail.stats.files, files_width, "file"),
                count(detail.stats.lines, lines_width, "line")
            );
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

/// Print the commits of each day or week as a sparkline that starts under
/// the bars of a report whose names are `name_width` wide, followed by
/// their total. Weeks are drawn once their commits reach back over half
/// of the line, or when the days have none to draw.
fn write_activity(activity: &Activity, name_width: usize, out: &mut impl Write) -> io::Result<()> {
    let total = |periods: &[u64]| periods.iter().sum::<u64>();
    let (days, weeks) = (&activity.daily_commits, &activity.weekly_commits);
    let older_half = &weeks[..weeks.len() / 2];
    let (periods, unit) = if total(older_half) > 0 || total(days) == 0 {
        (weeks, "weeks")
    } else {
        (days, "days")
    };
    // The bars start after the name, the share and the gaps around it.
    let label_width = name_width + "  100.0%  ".len();
    let commits = count(total(periods), 0, "commit");
    writeln!(
        out,
        "{:<label_width$}{}  {} in the last {} {unit}",
        "Activity",
        sparkline(periods),
        commits.trim_end(),
        periods.len()
    )
}

/// Draw each count as a block as tall as its share of the largest count,
/// in eighths of a cell, and as a dot when it is zero.
fn sparkline(counts: &[u64]) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = counts.iter().copied().max().unwrap_or(0);
    counts
        .iter()
        .map(|&n| match n {
            0 => '·',
            // Rounding up keeps a sliver for the quietest week with a commit.
            n => LEVELS[(n as u128 * 8).div_ceil(max as u128) as usize - 1],
        })
        .collect()
}

/// Write `n` grouped and right-aligned to `width`, followed by `unit`, made
/// plural unless `n` is 1 and padded so the columns after it stay aligned.
fn count(n: u64, width: usize, unit: &str) -> String {
    let unit = if n == 1 {
        format!("{unit} ")
    } else {
        format!("{unit}s")
    };
    format!("{:>width$} {unit}", grouped(n))
}

/// Write `n` with a comma between each group of three digits.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut grouped = String::with_capacity(digits.len() * 4 / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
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

    fn report(languages: Vec<(&'static Language, Stats)>, detailed: bool) -> Report {
        Report::new(
            &Scan {
                languages,
                unrecognized: 2,
                warnings: Vec::new(),
            },
            detailed,
        )
    }

    fn text(report: &Report) -> String {
        let mut out = Vec::new();
        write_text(report, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn json(report: &Report) -> serde_json::Value {
        let mut out = Vec::new();
        write_json(report, &mut out).unwrap();
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    fn ranks_by_lines_then_by_name() {
        let languages = vec![
            found("Rust", 3),
            found("Python", 5),
            found("Go", 3),
            found("C", 3),
        ];
        let report = report(languages, false);
        let names: Vec<_> = report.languages.iter().map(|row| row.name).collect();
        assert_eq!(names, ["Python", "C", "Go", "Rust"]);
    }

    #[test]
    fn shares_and_totals_cover_code_only() {
        let languages = vec![
            found("Rust", 3),
            found("HTML", 1),
            found("Markdown", 50),
            found("JSON", 50),
        ];
        let report = report(languages, true);
        let shares: Vec<_> = report
            .languages
            .iter()
            .map(|row| (row.name, row.percent))
            .collect();
        assert_eq!(shares, [("Rust", 75.0), ("HTML", 25.0)]);
        let summary = report.detail.unwrap();
        let total = summary.total;
        assert_eq!((total.files, total.lines, total.bytes), (2, 4, 40));
        assert_eq!(summary.unrecognized_files, 2);
    }

    #[test]
    fn detail_is_kept_only_when_asked_for() {
        let plain = report(vec![found("Rust", 3)], false);
        assert!(plain.detail.is_none());
        assert!(plain.languages[0].detail.is_none());

        let detailed = report(vec![found("Rust", 3)], true);
        assert!(detailed.detail.is_some());
        let row = detailed.languages[0].detail.as_ref().unwrap();
        assert_eq!((row.stats.files, row.stats.lines), (1, 3));
    }

    #[test]
    fn json_writes_detail_only_when_present() {
        let languages = || vec![found("Rust", 3), found("HTML", 1)];
        assert_eq!(
            json(&report(languages(), false)),
            serde_json::json!({
                "languages": [
                    { "name": "Rust", "percent": 75.0 },
                    { "name": "HTML", "percent": 25.0 }
                ]
            })
        );
        assert_eq!(
            json(&report(languages(), true)),
            serde_json::json!({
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
    fn text_aligns_names_and_draws_bars() {
        let report = report(vec![found("Rust", 1), found("Python", 3)], false);
        let quarter = "█".repeat(BAR_WIDTH / 4);
        assert_eq!(
            text(&report),
            format!(
                "Python   75.0%  {}\nRust     25.0%  {quarter}\n",
                quarter.repeat(3)
            )
        );
    }

    #[test]
    fn detailed_text_adds_aligned_counts_after_the_bar() {
        let mut languages = vec![found("Rust", 7), found("JavaScript", 123_456)];
        languages[1].1.files = 12;
        let text = text(&report(languages, true));
        let full = "█".repeat(BAR_WIDTH);
        let sliver = format!("{:<BAR_WIDTH$}", "▏");
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines,
            [
                format!("JavaScript  100.0%  {full}  12 files  123,456 lines"),
                format!("Rust          0.0%  {sliver}   1 file         7 lines"),
            ]
        );
    }

    /// A detailed report of one Rust file, with the commits of each day
    /// and week as its activity.
    fn report_with_activity(daily_commits: &[u64], weekly_commits: &[u64]) -> Report {
        let mut report = report(vec![found("Rust", 3)], true);
        report.detail.as_mut().unwrap().activity = Some(Activity {
            daily_commits: daily_commits.to_vec(),
            weekly_commits: weekly_commits.to_vec(),
        });
        report
    }

    #[test]
    fn text_draws_days_until_weeks_fill_half_the_line() {
        let lines = |daily: &[u64], weekly: &[u64]| {
            let text = text(&report_with_activity(daily, weekly));
            text.lines().last().unwrap().to_owned()
        };
        assert_eq!(
            lines(&[0, 2, 0, 1], &[0, 3]),
            "Activity      ·█·▄  3 commits in the last 4 days"
        );
        // A commit older than the days reach, in the newer half of the weeks.
        assert_eq!(
            lines(&[0, 2, 0, 1], &[0, 0, 1, 3]),
            "Activity      ·█·▄  3 commits in the last 4 days"
        );
        // The same commit in the older half.
        assert_eq!(
            lines(&[0, 2, 0, 1], &[0, 1, 0, 3]),
            "Activity      ·▃·█  4 commits in the last 4 weeks"
        );
        // Days with nothing to draw give way to weeks, whatever those hold.
        assert_eq!(
            lines(&[0, 0, 0, 0], &[0, 0, 1, 0]),
            "Activity      ··█·  1 commit in the last 4 weeks"
        );
        assert_eq!(
            lines(&[0, 0, 0, 0], &[0, 0]),
            "Activity      ··  0 commits in the last 2 weeks"
        );
    }

    #[test]
    fn text_draws_activity_under_the_bars() {
        let full = "█".repeat(BAR_WIDTH);
        assert_eq!(
            text(&report_with_activity(&[0, 1], &[1, 8, 4, 0, 1])),
            format!(
                "Rust  100.0%  {full}  1 file   3 lines\n\
                 \n\
                 Activity      ▁█▄·▁  14 commits in the last 5 weeks\n"
            )
        );
    }

    #[test]
    fn text_draws_activity_when_there_are_no_shares() {
        let mut report = report_with_activity(&[0], &[1, 0, 0]);
        report.languages.clear();
        assert_eq!(
            text(&report),
            "No recognized source files.\n\nActivity  █··  1 commit in the last 3 weeks\n"
        );
    }

    #[test]
    fn json_writes_activity_only_when_known() {
        let report = report_with_activity(&[1, 0], &[0, 2]);
        assert_eq!(
            json(&report)["activity"],
            serde_json::json!({ "daily_commits": [1, 0], "weekly_commits": [0, 2] })
        );
    }

    #[test]
    fn sparklines_scale_to_the_busiest_week() {
        assert_eq!(sparkline(&[]), "");
        assert_eq!(sparkline(&[0, 0]), "··");
        assert_eq!(sparkline(&[3]), "█");
        assert_eq!(sparkline(&[1, 2, 3, 4, 5, 6, 7, 8]), "▁▂▃▄▅▆▇█");
        assert_eq!(sparkline(&[1, 0, 1_000]), "▁·█");
    }

    #[test]
    fn counts_group_digits_and_agree_in_number() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(count(1, 3, "file"), "  1 file ");
        assert_eq!(count(1_000, 5, "line"), "1,000 lines");
    }

    #[test]
    fn text_explains_a_breakdown_with_no_shares() {
        for detailed in [false, true] {
            assert_eq!(
                text(&report(vec![found("Markdown", 9)], detailed)),
                "No recognized source files.\n"
            );
            assert_eq!(
                text(&report(vec![found("Rust", 0), found("C", 0)], detailed)),
                "Every recognized source file is empty.\n"
            );
        }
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
