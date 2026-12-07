//! Printing reports for a terminal.

use std::io::{self, Write};

use unicode_width::UnicodeWidthStr;

use super::{Breakdown, Report, Workspace};
use crate::cli::Unit;
use crate::git::Activity;
use crate::scan::Stats;

/// Width, in characters, of the bar drawn for a 100% share.
const BAR_WIDTH: usize = 24;

/// The narrowest bar drawn to fit a line, below which the line wraps instead.
const MIN_BAR_WIDTH: usize = 8;

/// Width of what a share line holds between the name and the bar.
const SHARE_WIDTH: usize = "  100.0%  ".len();

/// One line of a breakdown, whatever it is broken down by.
struct Share<'r> {
    /// The language's name or the directory's path.
    label: &'r str,
    /// Share of the breakdown's total, from 0 to 100.
    percent: f64,
    /// The row's totals, in a detailed report.
    stats: Option<Stats>,
}

/// The lines of `report`'s breakdown, largest first.
fn shares(report: &Report) -> Vec<Share<'_>> {
    match &report.breakdown {
        Breakdown::Languages(rows) => rows
            .iter()
            .map(|row| Share {
                label: row.name,
                percent: row.percent,
                stats: row.detail.as_ref().map(|d| d.stats),
            })
            .collect(),
        Breakdown::Directories { rows, .. } => rows
            .iter()
            .map(|row| Share {
                label: &row.path,
                percent: row.percent,
                stats: row.detail.as_ref().map(|d| d.stats),
            })
            .collect(),
    }
}

/// The singular word for one of `unit`, as counts write it.
fn unit_word(unit: Unit) -> &'static str {
    match unit {
        Unit::Lines => "line",
        Unit::Bytes => "byte",
        Unit::Files => "file",
    }
}

/// Print the report for a terminal: each share, then the recent activity
/// when the report holds it, leaving out what does not fit in lines of
/// `width` characters when that is known.
pub fn write_text(report: &Report, width: Option<usize>, out: &mut impl Write) -> io::Result<()> {
    let width = width.unwrap_or(usize::MAX);
    let shares = shares(report);
    let name_width = name_width(&shares);
    let bar_width = width
        .saturating_sub(name_width + SHARE_WIDTH)
        .clamp(MIN_BAR_WIDTH, BAR_WIDTH);
    // Each row's files, then its bytes when those are measured, else lines.
    let measured = |stats: &Stats| match report.unit {
        Unit::Bytes => stats.bytes,
        Unit::Lines | Unit::Files => stats.lines,
    };
    let second = match report.unit {
        Unit::Bytes => Unit::Bytes,
        Unit::Lines | Unit::Files => Unit::Lines,
    };
    // The counts go first, so that the bars only shrink once they are gone.
    let counts = count_widths(&shares, measured).filter(|&(files, other)| {
        let counts = "  ".len() + count_width(files) + "  ".len() + count_width(other);
        name_width + SHARE_WIDTH + BAR_WIDTH + counts <= width
    });
    write_shares(&shares, bar_width, counts, measured, second, out)?;
    let activity = report.detail.as_ref().and_then(|d| d.activity.as_ref());
    if let Some(activity) = activity {
        writeln!(out)?;
        let label_width = name_width + SHARE_WIDTH;
        write_activity(activity, label_width, bar_width, width, out)?;
    }
    Ok(())
}

/// Width, in terminal columns, of the widest label.
fn name_width(shares: &[Share]) -> usize {
    let labels = shares.iter().map(|share| share.label.width());
    labels.max().unwrap_or(0)
}

/// Widths of the widest file count and `measured` count, as numbers, when
/// the shares hold their totals.
fn count_widths(shares: &[Share], measured: impl Fn(&Stats) -> u64) -> Option<(usize, usize)> {
    let stats = || shares.iter().filter_map(|share| share.stats.as_ref());
    let widest = |stat: &dyn Fn(&Stats) -> u64| {
        let widths = stats().map(|stats| grouped(stat(stats)).len());
        widths.max().unwrap_or(0)
    };
    stats().next()?;
    Some((widest(&|stats| stats.files), widest(&measured)))
}

/// Width of a count written by `count` with a number `width` wide.
fn count_width(width: usize) -> usize {
    width + " lines".len()
}

/// Print each share, one per line, largest first, with a bar `bar_width`
/// wide for a 100% share and, given `counts`, the widths of its files and
/// its `measured` count in `second`, those after the bar, or say why there
/// are no shares to print.
fn write_shares(
    shares: &[Share],
    bar_width: usize,
    counts: Option<(usize, usize)>,
    measured: impl Fn(&Stats) -> u64,
    second: Unit,
    out: &mut impl Write,
) -> io::Result<()> {
    if shares.is_empty() {
        return writeln!(out, "No recognized source files.");
    }
    // Any line counted gives some language a share above zero.
    if shares.iter().all(|share| share.percent == 0.0) {
        return writeln!(out, "Every recognized source file is empty.");
    }
    let name_width = name_width(shares);
    for share in shares {
        let mut line = format!(
            "{}  {:>5.1}%  {:<bar_width$}",
            pad(share.label, name_width),
            share.percent,
            bar(share.percent, bar_width)
        );
        if let (Some(stats), Some((files_width, other_width))) = (&share.stats, counts) {
            line += &format!(
                "  {}  {}",
                count(stats.files, files_width, "file"),
                count(measured(stats), other_width, unit_word(second))
            );
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

/// Print the commits of each day, or of each week once those reach back
/// over half of the line or the days have none, as a sparkline of the
/// latest `bar_width` of them that starts `label_width` characters in,
/// under the bars, followed by their total when it fits in `width`.
fn write_activity(
    activity: &Activity,
    label_width: usize,
    bar_width: usize,
    width: usize,
    out: &mut impl Write,
) -> io::Result<()> {
    let total = |periods: &[u64]| periods.iter().sum::<u64>();
    let (days, weeks) = (&activity.daily_commits, &activity.weekly_commits);
    let older_half = &weeks[..weeks.len() / 2];
    let (periods, unit) = if total(older_half) > 0 || total(days) == 0 {
        (weeks, "weeks")
    } else {
        (days, "days")
    };
    let shown = &periods[periods.len().saturating_sub(bar_width)..];
    let mut line = format!("{:<label_width$}{}", "Activity", sparkline(shown));
    let commits = count(total(shown), 0, "commit");
    let commits = format!(
        "  {} in the last {} {unit}",
        commits.trim_end(),
        shown.len()
    );
    if line.chars().count() + commits.len() <= width {
        line += &commits;
    }
    writeln!(out, "{line}")
}

/// Print the workspace overview for a terminal: each repository's path,
/// leading language, total and day of last commit, in aligned columns,
/// leaving out the days when a line would not fit in `width` characters.
pub fn write_workspace_text(
    workspace: &Workspace,
    width: Option<usize>,
    out: &mut impl Write,
) -> io::Result<()> {
    let rows = &workspace.repositories;
    if rows.is_empty() {
        return writeln!(out, "No repositories found.");
    }
    let widest = |text: &dyn Fn(usize) -> String| {
        let widths = (0..rows.len()).map(|i| text(i).width());
        widths.max().unwrap_or(0)
    };
    let path_width = widest(&|i| rows[i].path.clone());
    let language_width = widest(&|i| rows[i].language.unwrap_or("").to_owned());
    let total_width = widest(&|i| grouped(rows[i].total));
    let unit = unit_word(workspace.unit);
    let lines: Vec<_> = rows
        .iter()
        .map(|row| {
            let line = format!(
                "{}  {}  {}",
                pad(&row.path, path_width),
                pad(row.language.unwrap_or(""), language_width),
                count(row.total, total_width, unit),
            );
            (line, row.last_commit.as_deref().unwrap_or(""))
        })
        .collect();
    let dates_fit = width.is_none_or(|width| {
        let widths = lines.iter().map(|(line, day)| line.width() + 2 + day.len());
        widths.max().unwrap_or(0) <= width
    });
    for (line, day) in lines {
        let line = if dates_fit {
            format!("{line}  {day}")
        } else {
            line
        };
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

/// `text` followed by spaces to fill `width` terminal columns.
fn pad(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(text.width())))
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

/// Draw a share as a bar of block characters, in eighths of a cell, that
/// is `width` cells for a 100% share.
fn bar(percent: f64, width: usize) -> String {
    const PARTIAL: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let eighths = (percent.clamp(0.0, 100.0) / 100.0 * (width * 8) as f64).round() as usize;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language;
    use crate::report::{RepositoryRow, Selection};
    use crate::scan::{Count, Scan};

    /// A count for `name` in `group` with one file of `lines` lines.
    fn found(group: &str, name: &str, lines: u64) -> Count {
        let language = language::named(name).unwrap();
        Count {
            group: group.to_owned(),
            language,
            code: language.kind.is_code(),
            stats: Stats {
                files: 1,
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

    fn report(counts: Vec<Count>, detailed: bool) -> Report {
        Report::languages(&scan(counts), &Selection::default(), detailed)
    }

    fn text(report: &Report) -> String {
        text_in(report, None)
    }

    /// The text of `report` in lines `width` characters wide, if given.
    fn text_in(report: &Report, width: Option<usize>) -> String {
        let mut out = Vec::new();
        write_text(report, width, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn text_aligns_names_and_draws_bars() {
        let report = report(vec![found(".", "Rust", 1), found(".", "Python", 3)], false);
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
        let mut languages = vec![found(".", "Rust", 7), found(".", "JavaScript", 123_456)];
        languages[1].stats.files = 12;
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

    #[test]
    fn detailed_text_by_bytes_counts_bytes() {
        let selection = Selection {
            unit: Unit::Bytes,
            ..Selection::default()
        };
        let report = Report::languages(&scan(vec![found(".", "Rust", 100)]), &selection, true);
        let full = "█".repeat(BAR_WIDTH);
        assert_eq!(
            text(&report),
            format!("Rust  100.0%  {full}  1 file   1,000 bytes\n")
        );
    }

    #[test]
    fn directories_are_labeled_by_path() {
        let counts = vec![found(".", "Rust", 1), found("src/app", "Rust", 3)];
        let report = Report::directories(&scan(counts), &Selection::default(), 2, false);
        let quarter = "█".repeat(BAR_WIDTH / 4);
        assert_eq!(
            text(&report),
            format!(
                "src/app   75.0%  {}\n.         25.0%  {quarter}\n",
                quarter.repeat(3)
            )
        );
    }

    #[test]
    fn wide_labels_are_measured_in_columns() {
        let counts = vec![found("日本", "Rust", 1), found("abcde", "Rust", 3)];
        let report = Report::directories(&scan(counts), &Selection::default(), 1, false);
        let lines: Vec<_> = text_in(&report, Some(40))
            .lines()
            .map(str::to_owned)
            .collect();
        assert!(lines[1].starts_with("日本    25.0%"), "{lines:?}");
        assert!(lines.iter().all(|line| line.width() <= 40), "{lines:?}");
    }

    /// A detailed report of one Rust file, with the commits of each day
    /// and week as its activity.
    fn report_with_activity(daily_commits: &[u64], weekly_commits: &[u64]) -> Report {
        let mut report = report(vec![found(".", "Rust", 3)], true);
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
    fn narrow_text_drops_the_counts_then_shrinks_the_bars() {
        let languages = || vec![found(".", "Rust", 1), found(".", "Python", 3)];
        let full = "█".repeat(BAR_WIDTH);
        let one = || vec![found(".", "Rust", 3)];
        let detailed = text_in(&report(one(), true), Some(56));
        assert_eq!(
            detailed,
            format!("Rust  100.0%  {full}  1 file   3 lines\n")
        );
        let detailed = text_in(&report(one(), true), Some(55));
        assert_eq!(detailed, format!("Rust  100.0%  {full}\n"));
        // The plain lines are 40 wide with a full bar.
        assert_eq!(
            text_in(&report(languages(), false), Some(40)),
            text(&report(languages(), false))
        );
        assert_eq!(
            text_in(&report(languages(), true), Some(28)),
            "Python   75.0%  █████████\nRust     25.0%  ███\n"
        );
        // Below the narrowest bar, the lines are left to wrap.
        assert_eq!(
            text_in(&report(languages(), true), Some(10)),
            "Python   75.0%  ██████\nRust     25.0%  ██\n"
        );
    }

    #[test]
    fn narrow_text_drops_the_total_then_the_oldest_activity() {
        let report = report_with_activity(&[0], &[1, 8, 4, 0, 1]);
        let last = |width| {
            text_in(&report, Some(width))
                .lines()
                .last()
                .unwrap()
                .to_owned()
        };
        // The line is 51 wide with everything.
        assert_eq!(
            last(51),
            "Activity      ▁█▄·▁  14 commits in the last 5 weeks"
        );
        assert_eq!(last(50), "Activity      ▁█▄·▁");
        let weeks: Vec<u64> = (1..=24).collect();
        let report = report_with_activity(&[0], &weeks);
        let last = text_in(&report, Some(4 + SHARE_WIDTH + 10));
        assert_eq!(
            last.lines().last().unwrap(),
            format!("Activity      {}", sparkline(&weeks[14..]))
        );
    }

    #[test]
    fn text_draws_activity_when_there_are_no_shares() {
        let mut report = report_with_activity(&[0], &[1, 0, 0]);
        report.breakdown = Breakdown::Languages(Vec::new());
        assert_eq!(
            text(&report),
            "No recognized source files.\n\nActivity  █··  1 commit in the last 3 weeks\n"
        );
    }

    #[test]
    fn text_explains_a_breakdown_with_no_shares() {
        for detailed in [false, true] {
            assert_eq!(
                text(&report(vec![found(".", "Markdown", 9)], detailed)),
                "No recognized source files.\n"
            );
            let empty = vec![found(".", "Rust", 0), found(".", "C", 0)];
            assert_eq!(
                text(&report(empty, detailed)),
                "Every recognized source file is empty.\n"
            );
        }
    }

    #[test]
    fn workspace_text_aligns_columns_and_drops_days_that_do_not_fit() {
        let selection = Selection::default();
        let row = |path: &str, counts, day: Option<&str>| {
            let day = day.map(str::to_owned);
            RepositoryRow::new(path.into(), &scan(counts), day, &selection, false)
        };
        let workspace = Workspace {
            unit: Unit::Lines,
            repositories: vec![
                row("alpha", vec![found(".", "Rust", 1_200)], Some("2026-12-01")),
                row("b", vec![found(".", "Python", 1)], Some("2026-01-31")),
                row("empty", vec![], None),
            ],
            warnings: None,
        };
        let text = |width| {
            let mut out = Vec::new();
            write_workspace_text(&workspace, width, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(
            text(None),
            "alpha  Rust    1,200 lines  2026-12-01\n\
             b      Python      1 line   2026-01-31\n\
             empty              0 lines\n"
        );
        assert_eq!(text(Some(38)), text(None));
        assert_eq!(
            text(Some(37)),
            "alpha  Rust    1,200 lines\n\
             b      Python      1 line\n\
             empty              0 lines\n"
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
    fn bars_scale_and_never_vanish() {
        assert_eq!(bar(100.0, BAR_WIDTH), "█".repeat(BAR_WIDTH));
        assert_eq!(bar(50.0, BAR_WIDTH), "█".repeat(BAR_WIDTH / 2));
        assert_eq!(bar(50.0, 8), "████");
        assert_eq!(bar(0.1, BAR_WIDTH), "▏");
        assert_eq!(bar(0.0, BAR_WIDTH), "");
    }
}
