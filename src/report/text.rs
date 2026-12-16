//! Printing reports for a terminal.

use std::io::{self, Write};

use unicode_width::UnicodeWidthStr;

use super::compare::{ChangeBreakdown, difference};
use super::{Breakdown, Delta, Overview, ProjectRow, Report, Trend, percent};
use crate::cli::Unit;
use crate::git::{Activity, GitSummary};
use crate::scan::Stats;

/// Width, in characters, of the bar drawn for a 100% share.
const BAR_WIDTH: usize = 24;

/// The narrowest bar drawn to fit a line, below which the line wraps instead.
const MIN_BAR_WIDTH: usize = 8;

/// Width of what a share line holds between the name and the bar.
const SHARE_WIDTH: usize = "  100.0%  ".len();

/// The narrowest column the labels of the sections after the shares take.
const LABEL_WIDTH: usize = "Projects  ".len();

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
/// and what git says when the report holds them, then the projects when it
/// holds those, leaving out what does not fit in lines of `width`
/// characters when that is known.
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
    // Sections after the shares start their content under the bars.
    let label_width = name_width + SHARE_WIDTH;
    let git = report.git.as_ref().map(git_lines).unwrap_or_default();
    if report.activity.is_some() || !git.is_empty() {
        writeln!(out)?;
        if let Some(activity) = &report.activity {
            write_activity(activity, label_width, bar_width, width, out)?;
        }
        write_labeled(&git, label_width, LABEL_WIDTH, width, out)?;
    }
    if let Some(projects) = &report.projects {
        writeln!(out)?;
        write_projects(projects, label_width, width, out)?;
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
    let commits = counted(total(shown), "commit");
    let commits = format!("  {commits} in the last {} {unit}", shown.len());
    if line.chars().count() + commits.len() <= width {
        line += &commits;
    }
    writeln!(out, "{line}")
}

/// The lines that say what git knows about the repository, as labels and
/// what follows them.
fn git_lines(git: &GitSummary) -> Vec<(&'static str, String)> {
    let head = git.head.as_deref().map(|id| &id[..id.len().min(7)]);
    let mut branch = match (&git.branch, head) {
        (Some(branch), Some(head)) => format!("{branch} at {head}"),
        (None, Some(head)) => format!("detached at {head}"),
        (Some(branch), None) => format!("{branch}, no commits yet"),
        (None, None) => String::from("detached"),
    };
    if git.shallow {
        branch += ", shallow clone";
    }
    let history = if git.commits == 0 {
        String::from("no commits")
    } else {
        let mut history = format!(
            "{} by {}",
            counted(git.commits, "commit"),
            counted(git.contributors, "contributor")
        );
        if let Some(day) = &git.last_commit {
            history += &format!(", the last on {day}");
        }
        history
    };
    let (insertions, deletions) = (git.changes.insertions, git.changes.deletions);
    let changes = if insertions == 0 && deletions == 0 && git.untracked_files == 0 {
        String::from("none")
    } else {
        format!(
            "+{} -{} lines, {}",
            grouped(insertions),
            grouped(deletions),
            counted(git.untracked_files, "untracked file")
        )
    };
    vec![
        ("Branch", branch),
        ("History", history),
        ("Changes", changes),
    ]
}

/// Print each label and what follows it on a line of its own, the latter
/// `label_width` characters in, or `nearest` when that keeps every line
/// within `width`.
fn write_labeled(
    lines: &[(&str, String)],
    label_width: usize,
    nearest: usize,
    width: usize,
    out: &mut impl Write,
) -> io::Result<()> {
    let widest = lines.iter().map(|(_, text)| text.width()).max();
    let label_width = match widest {
        Some(widest) if label_width + widest > width => nearest.min(label_width),
        _ => label_width,
    };
    for (label, text) in lines {
        writeln!(out, "{}", format!("{label:<label_width$}{text}").trim_end())?;
    }
    Ok(())
}

/// Print the projects as a table labeled `Projects`, `label_width`
/// characters in, or nearer when that keeps every line within `width`, and
/// leaving out names, licenses and then frameworks when it does not.
fn write_projects(
    projects: &[ProjectRow],
    label_width: usize,
    width: usize,
    out: &mut impl Write,
) -> io::Result<()> {
    if projects.is_empty() {
        return write_labeled(
            &[("Projects", String::from("none"))],
            label_width,
            LABEL_WIDTH,
            width,
            out,
        );
    }
    let cells: Vec<[&str; 5]> = projects
        .iter()
        .map(|project| {
            [
                project.path.as_str(),
                project.build_tool.as_str(),
                project.framework.as_deref().unwrap_or(""),
                project.license.as_deref().unwrap_or(""),
                project.name.as_deref().unwrap_or(""),
            ]
        })
        .collect();
    let column_width = |column: usize| cells.iter().map(|row| row[column].width()).max();
    // A column no project has anything in takes no room.
    let mut columns: Vec<usize> = (0..5).filter(|&c| column_width(c) > Some(0)).collect();
    let table = |columns: &[usize]| -> Vec<String> {
        let widths: Vec<_> = columns
            .iter()
            .map(|&c| column_width(c).unwrap_or(0))
            .collect();
        let line = |row: &[&str; 5]| {
            let padded = columns.iter().zip(&widths);
            let padded = padded.map(|(&column, &width)| pad(row[column], width));
            padded.collect::<Vec<_>>().join("  ").trim_end().to_owned()
        };
        cells.iter().map(line).collect()
    };
    let lines = loop {
        let lines = table(&columns);
        let widest = lines.iter().map(|line| line.width()).max().unwrap_or(0);
        // The path and the build tool stay, and the line wraps past them.
        if LABEL_WIDTH + widest <= width || columns.len() <= 2 {
            break lines;
        }
        columns.pop();
    };
    let labeled: Vec<_> = lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| (if i == 0 { "Projects" } else { "" }, line))
        .collect();
    write_labeled(&labeled, label_width, LABEL_WIDTH, width, out)
}

/// One line of an overview: a repository, or all of them.
struct OverviewLine<'o> {
    /// The repository's path, or the label of the line that adds them up.
    label: &'o str,
    /// The leading language, or nothing when nothing was counted.
    language: &'o str,
    /// The total in the overview's unit.
    total: u64,
    /// The day of the latest commit, or nothing when git knows none.
    day: &'o str,
}

/// Print the workspace overview for a terminal: each repository's path,
/// leading language, total and day of last commit, then a line that adds
/// them up, in aligned columns, leaving out the days when a line would not
/// fit in `width` characters.
pub fn write_overview_text(
    overview: &Overview,
    width: Option<usize>,
    out: &mut impl Write,
) -> io::Result<()> {
    let rows = &overview.repositories;
    if rows.is_empty() {
        return writeln!(out, "No repositories found.");
    }
    let repositories = rows.iter().map(|row| OverviewLine {
        label: &row.path,
        language: row.language.unwrap_or(""),
        total: row.total,
        day: row.last_commit.as_deref().unwrap_or(""),
    });
    let all = OverviewLine {
        // What could not be read is missing from the sum.
        label: if overview.partial { "Partial" } else { "Total" },
        language: overview.languages.first().map_or("", |row| row.name),
        total: rows.iter().map(|row| row.total).sum(),
        day: rows
            .iter()
            .filter_map(|row| row.last_commit.as_deref())
            .max()
            .unwrap_or(""),
    };
    let tallies: Vec<_> = repositories.chain([all]).collect();
    let widest = |text: &dyn Fn(&OverviewLine) -> String| {
        let widths = tallies.iter().map(|tally| text(tally).width());
        widths.max().unwrap_or(0)
    };
    let label_width = widest(&|tally| tally.label.to_owned());
    let language_width = widest(&|tally| tally.language.to_owned());
    let total_width = widest(&|tally| grouped(tally.total));
    let unit = unit_word(overview.unit);
    let lines: Vec<_> = tallies
        .iter()
        .map(|tally| {
            let line = format!(
                "{}  {}  {}",
                pad(tally.label, label_width),
                pad(tally.language, language_width),
                count(tally.total, total_width, unit),
            );
            (line, tally.day)
        })
        .collect();
    let dates_fit = width.is_none_or(|width| {
        let widths = lines.iter().map(|(line, day)| line.width() + 2 + day.len());
        widths.max().unwrap_or(0) <= width
    });
    for (i, (line, day)) in lines.into_iter().enumerate() {
        // A blank line sets the sum apart from the repositories.
        if i == rows.len() {
            writeln!(out)?;
        }
        let line = if dates_fit {
            format!("{line}  {day}")
        } else {
            line
        };
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

/// One line of a comparison, whatever it is broken down by.
struct Change<'d> {
    /// The language's name or the directory's path.
    label: &'d str,
    /// How much it grew, in the comparison's unit.
    change: i64,
    /// What it measured at the commit and measures now, in a detailed
    /// comparison.
    sides: Option<(u64, u64)>,
}

/// The lines of `delta`'s breakdown, largest change first.
fn changes(delta: &Delta) -> Vec<Change<'_>> {
    let sides = |before: &Stats, after: &Stats| {
        let measured = |stats: &Stats| match delta.unit {
            Unit::Lines => stats.lines,
            Unit::Bytes => stats.bytes,
            Unit::Files => stats.files,
        };
        (measured(before), measured(after))
    };
    match &delta.breakdown {
        ChangeBreakdown::Languages(rows) => rows
            .iter()
            .map(|row| Change {
                label: row.name,
                change: row.change,
                sides: row.detail.as_ref().map(|d| sides(&d.before, &d.after)),
            })
            .collect(),
        ChangeBreakdown::Directories { rows, .. } => rows
            .iter()
            .map(|row| Change {
                label: &row.path,
                change: row.change,
                sides: row.detail.as_ref().map(|d| sides(&d.before, &d.after)),
            })
            .collect(),
    }
}

/// Print the comparison for a terminal: how much each language or
/// directory changed, with a bar for its share of all that changed, then
/// the commit compared with, the change in all and how many files changed.
/// A detailed comparison adds what each row measured at the commit and now,
/// which is left out when a line would not fit in `width` characters, as
/// part of the bars is after that; the closing lines then start nearer the
/// left edge when that makes them fit.
pub fn write_delta_text(
    delta: &Delta,
    width: Option<usize>,
    out: &mut impl Write,
) -> io::Result<()> {
    let width = width.unwrap_or(usize::MAX);
    let rows = changes(delta);
    let sections = delta_sections(delta);
    // The rows and the lines after them share one column of labels.
    let labels = rows.iter().map(|row| row.label.width());
    let labels = labels.chain(sections.iter().map(|(label, _)| label.len()));
    let label_width = labels.max().unwrap_or(0);
    if rows.is_empty() {
        writeln!(out, "No recognized source files.")?;
    }
    let unit = unit_word(delta.unit);
    let widest = |text: &dyn Fn(&Change) -> String| {
        let widths = rows.iter().map(|row| text(row).len());
        widths.max().unwrap_or(0)
    };
    let number_width = widest(&|row| signed(row.change));
    let fixed = label_width + "  ".len() + count_width(number_width) + "  ".len();
    let bar_width = width.saturating_sub(fixed).clamp(MIN_BAR_WIDTH, BAR_WIDTH);
    let side = |row: &Change, pick: fn((u64, u64)) -> u64| row.sides.map(pick).map(grouped);
    let (before_width, after_width) = (
        widest(&|row| side(row, |sides| sides.0).unwrap_or_default()),
        widest(&|row| side(row, |sides| sides.1).unwrap_or_default()),
    );
    let sides = "  ".len() + before_width + " → ".width() + after_width;
    let sides_fit = fixed + BAR_WIDTH + sides <= width;
    let all = rows.iter().map(|row| row.change.unsigned_abs());
    let all = all.fold(0u64, u64::saturating_add);
    for row in &rows {
        let share = percent(row.change.unsigned_abs(), all);
        let mut line = format!(
            "{}  {}  {:<bar_width$}",
            pad(row.label, label_width),
            signed_count(row.change, number_width, unit),
            bar(share, bar_width)
        );
        if let (Some((before, after)), true) = (row.sides, sides_fit) {
            let (before, after) = (grouped(before), grouped(after));
            line += &format!("  {before:>before_width$} → {after:>after_width$}");
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    writeln!(out)?;
    let nearest = sections.iter().map(|(label, _)| label.len()).max();
    let nearest = nearest.unwrap_or(0) + "  ".len();
    write_labeled(&sections, label_width + "  ".len(), nearest, width, out)
}

/// The lines after a comparison's rows, as labels and what follows them:
/// the commit, the change in all, and how many files changed.
fn delta_sections(delta: &Delta) -> Vec<(&'static str, String)> {
    let reference = &delta.reference;
    let id = &reference.commit[..reference.commit.len().min(7)];
    // An id that names itself is said once.
    let named = !reference.name.is_empty() && reference.commit.starts_with(&reference.name);
    let since = match named {
        true => format!("{id}, {}", reference.date),
        false => format!("{} at {id}, {}", reference.name, reference.date),
    };
    let unit = unit_word(delta.unit);
    let mut total = signed_count(delta.change, 0, unit).trim_end().to_owned();
    if let Some(detail) = &delta.detail {
        let measured = |stats: &Stats| match delta.unit {
            Unit::Lines => stats.lines,
            Unit::Bytes => stats.bytes,
            Unit::Files => stats.files,
        };
        let before = grouped(measured(&detail.before.total));
        let after = grouped(measured(&detail.after.total));
        total += &format!(", {before} → {after}");
    }
    let files = [
        (delta.files.added, "added"),
        (delta.files.removed, "removed"),
        (delta.files.modified, "modified"),
        (delta.files.renamed, "renamed"),
    ];
    let files: Vec<_> = files
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, how)| format!("{} {how}", grouped(*n)))
        .collect();
    let files = match files.is_empty() {
        true => String::from("none changed"),
        false => files.join(", "),
    };
    vec![("Since", since), ("Total", total), ("Files", files)]
}

/// Print the trend for a terminal: for each commit, then for the directory
/// as it is now, its name, the day of the commit, its total, how much that
/// is over the line before, and a bar scaled to the largest total. The
/// bars narrow, and then the days are left out, when a line would not fit
/// in `width` characters.
pub fn write_trend_text(
    trend: &Trend,
    width: Option<usize>,
    out: &mut impl Write,
) -> io::Result<()> {
    let points = &trend.points;
    let label = |i: usize| points[i].reference.as_deref().unwrap_or("now");
    let date = |i: usize| points[i].date.as_deref().unwrap_or("");
    let change = |i: usize| match i.checked_sub(1) {
        Some(before) => signed(difference(points[before].total, points[i].total)),
        None => String::new(),
    };
    let widest = |text: &dyn Fn(usize) -> String| {
        let widths = (0..points.len()).map(|i| text(i).width());
        widths.max().unwrap_or(0)
    };
    let label_width = widest(&|i| label(i).to_owned());
    let date_width = widest(&|i| date(i).to_owned());
    let total_width = widest(&|i| grouped(points[i].total));
    let change_width = widest(&change);
    let largest = points.iter().map(|point| point.total).max().unwrap_or(0);
    let fixed = |dates: bool| {
        let dates = if dates { date_width + "  ".len() } else { 0 };
        let total = count_width(total_width) + "  ".len();
        label_width + "  ".len() + dates + total + change_width + "  ".len()
    };
    let dates = width.is_none_or(|width| fixed(true) + MIN_BAR_WIDTH <= width);
    let bar_width = width
        .unwrap_or(usize::MAX)
        .saturating_sub(fixed(dates))
        .clamp(MIN_BAR_WIDTH, BAR_WIDTH);
    let unit = unit_word(trend.unit);
    for (i, point) in points.iter().enumerate() {
        let mut line = pad(label(i), label_width);
        if dates {
            line += &format!("  {}", pad(date(i), date_width));
        }
        line += &format!(
            "  {}  {:>change_width$}  {}",
            count(point.total, total_width, unit),
            change(i),
            bar(percent(point.total, largest), bar_width)
        );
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

/// Write `n` grouped, with its sign unless it is zero.
fn signed(n: i64) -> String {
    let sign = match n {
        0 => "",
        1.. => "+",
        _ => "-",
    };
    format!("{sign}{}", grouped(n.unsigned_abs()))
}

/// Write `n` signed and right-aligned to `width`, followed by `unit`, made
/// plural unless it is one more or one less, and padded so the columns
/// after it stay aligned.
fn signed_count(n: i64, width: usize, unit: &str) -> String {
    let unit = if n.unsigned_abs() == 1 {
        format!("{unit} ")
    } else {
        format!("{unit}s")
    };
    format!("{:>width$} {unit}", signed(n))
}

/// Write `n` grouped, followed by `unit`, made plural unless `n` is 1.
fn counted(n: u64, unit: &str) -> String {
    count(n, 0, unit).trim_end().to_owned()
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
    use crate::cli::Sort;
    use crate::compare::Comparison;
    use crate::git::{Changes, Reference};
    use crate::language;
    use crate::project::{Ecosystem, Fact, Project};
    use crate::report::{Selection, TrendPoint};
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
        report.activity = Some(Activity {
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

    /// What git says about a repository on `main` with some history and
    /// some changes.
    fn git() -> GitSummary {
        GitSummary {
            branch: Some(String::from("main")),
            head: Some(String::from("0123456789abcdef0123456789abcdef01234567")),
            shallow: false,
            commits: 1_204,
            contributors: 12,
            last_commit: Some(String::from("2026-12-06")),
            changes: Changes {
                insertions: 1_120,
                deletions: 30,
            },
            untracked_files: 1,
        }
    }

    #[test]
    fn text_says_what_git_knows_after_the_activity() {
        let mut report = report_with_activity(&[0, 1], &[1, 0]);
        report.git = Some(git());
        let lines: Vec<_> = text(&report).lines().skip(2).map(str::to_owned).collect();
        assert_eq!(
            lines,
            [
                "Activity      █·  1 commit in the last 2 weeks",
                "Branch        main at 0123456",
                "History       1,204 commits by 12 contributors, the last on 2026-12-06",
                "Changes       +1,120 -30 lines, 1 untracked file",
            ]
        );
    }

    #[test]
    fn git_lines_tell_detached_empty_shallow_and_clean_repositories_apart() {
        let detached = GitSummary {
            branch: None,
            shallow: true,
            ..git()
        };
        assert_eq!(
            git_lines(&detached)[0].1,
            "detached at 0123456, shallow clone"
        );
        let empty = GitSummary {
            head: None,
            commits: 0,
            contributors: 0,
            last_commit: None,
            changes: Changes::default(),
            untracked_files: 0,
            ..git()
        };
        let lines: Vec<_> = git_lines(&empty)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        assert_eq!(lines, ["main, no commits yet", "no commits", "none"]);
    }

    #[test]
    fn git_lines_move_left_rather_than_overflow() {
        let mut report = report(vec![found(".", "JavaScript", 3)], false);
        report.git = Some(git());
        // "JavaScript" and the share take 20 columns, the history 56.
        let history = |width| {
            let text = text_in(&report, Some(width));
            text.lines().nth(3).unwrap().to_owned()
        };
        assert!(history(76).starts_with(&format!("{:20}1,204", "History")));
        assert!(history(75).starts_with(&format!("{:10}1,204", "History")));
    }

    /// A project of `ecosystem` built by `tool` in `path`, with `facts`
    /// (framework, license and name) taken from its manifest.
    fn project(
        path: &str,
        ecosystem: Ecosystem,
        tool: &str,
        facts: [Option<&str>; 3],
    ) -> ProjectRow {
        let manifest = format!("{path}/manifest");
        let fact = |value: &str| Fact {
            value: value.to_owned(),
            evidence: manifest.clone(),
        };
        let project = Project {
            path: path.to_owned(),
            ecosystem,
            manifest: manifest.clone(),
            build_tool: fact(tool),
            framework: facts[0].map(fact),
            license: facts[1].map(fact),
            name: facts[2].map(fact),
        };
        ProjectRow::new(&project, false)
    }

    #[test]
    fn projects_are_a_table_after_the_rest() {
        let mut report = report(vec![found(".", "Rust", 3)], false);
        report.projects = Some(vec![
            project(
                ".",
                Ecosystem::Cargo,
                "Cargo",
                [None, Some("MIT"), Some("brx")],
            ),
            project(
                "web",
                Ecosystem::Npm,
                "pnpm",
                [Some("Next.js"), None, Some("site")],
            ),
            project(
                "infra",
                Ecosystem::Terraform,
                "Terraform",
                [None, None, None],
            ),
        ]);
        let full = "█".repeat(BAR_WIDTH);
        assert_eq!(
            text(&report),
            format!(
                "Rust  100.0%  {full}\n\
                 \n\
                 Projects      .      Cargo               MIT  brx\n\
                 \x20             web    pnpm       Next.js       site\n\
                 \x20             infra  Terraform\n"
            )
        );
        // Names go first, then licenses, then frameworks.
        let lines = |width| {
            let text = text_in(&report, Some(width));
            text.lines().skip(2).map(str::to_owned).collect::<Vec<_>>()
        };
        // The widest line is 36 columns, without names 30, without licenses
        // 25 and without frameworks 16.
        assert_eq!(
            lines(50)[1],
            format!("{:14}web    pnpm       Next.js       site", "")
        );
        assert_eq!(
            lines(49)[1],
            format!("{:10}web    pnpm       Next.js       site", "")
        );
        assert_eq!(lines(45)[1], format!("{:14}web    pnpm       Next.js", ""));
        assert_eq!(lines(40)[0], "Projects  .      Cargo               MIT");
        assert_eq!(lines(39)[1], format!("{:14}web    pnpm       Next.js", ""));
        assert_eq!(lines(35)[1], format!("{:10}web    pnpm       Next.js", ""));
        assert_eq!(lines(34)[1], format!("{:14}web    pnpm", ""));
        assert_eq!(lines(10)[2], format!("{:10}infra  Terraform", ""));
    }

    #[test]
    fn no_projects_is_said_so() {
        let mut report = report(vec![found(".", "Rust", 3)], false);
        report.projects = Some(Vec::new());
        assert!(text(&report).ends_with("\n\nProjects      none\n"));
    }

    /// The text of the overview of `repositories`, each its path, counts
    /// and the day of its last commit, partial or not, in lines `width`
    /// wide.
    fn overview_text(
        repositories: Vec<(&str, Vec<Count>, Option<&str>)>,
        partial: bool,
        width: Option<usize>,
    ) -> String {
        let scans: Vec<_> = repositories
            .into_iter()
            .map(|(path, counts, day)| (path.to_owned(), scan(counts), day.map(str::to_owned)))
            .collect();
        let listed = scans
            .iter()
            .map(|(path, scan, day)| (path.clone(), scan, day.clone()));
        let selection = Selection::default();
        let overview = Overview::new(listed, &selection, Sort::Path, partial, Vec::new(), false);
        let mut out = Vec::new();
        write_overview_text(&overview, width, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn an_overview_aligns_columns_and_drops_days_that_do_not_fit() {
        let repositories = || {
            vec![
                ("alpha", vec![found(".", "Rust", 1_200)], Some("2026-12-01")),
                ("b", vec![found(".", "Python", 1)], Some("2026-01-31")),
                ("empty", vec![], None),
            ]
        };
        let text = |width| overview_text(repositories(), false, width);
        assert_eq!(
            text(None),
            "alpha  Rust    1,200 lines  2026-12-01\n\
             b      Python      1 line   2026-01-31\n\
             empty              0 lines\n\
             \n\
             Total  Rust    1,201 lines  2026-12-01\n"
        );
        assert_eq!(text(Some(38)), text(None));
        assert_eq!(
            text(Some(37)),
            "alpha  Rust    1,200 lines\n\
             b      Python      1 line\n\
             empty              0 lines\n\
             \n\
             Total  Rust    1,201 lines\n"
        );
    }

    #[test]
    fn a_partial_overview_says_so_in_its_last_line() {
        let text = overview_text(vec![("a", vec![found(".", "C", 2)], None)], true, None);
        assert_eq!(text, "a        C  2 lines\n\nPartial  C  2 lines\n");
        for partial in [false, true] {
            let none = overview_text(Vec::new(), partial, None);
            assert_eq!(none, "No repositories found.\n");
        }
    }

    /// The comparison of `before` with `after`, since the commit `v1`.
    fn delta(before: Vec<Count>, after: Vec<Count>, unit: Unit, detailed: bool) -> Delta {
        let comparison = Comparison {
            reference: reference("v1"),
            before: scan(before),
            after: scan(after),
            changes: Vec::new(),
        };
        let selection = Selection {
            unit,
            ..Selection::default()
        };
        Delta::new(&comparison, &selection, None, detailed)
    }

    /// The commit `1a2b3c4d5e`, made on 2026-11-28 and given as `name`.
    fn reference(name: &str) -> Reference {
        Reference {
            name: name.to_owned(),
            commit: String::from("1a2b3c4d5e"),
            date: String::from("2026-11-28"),
        }
    }

    /// The text of `delta` in lines `width` characters wide, if given.
    fn delta_text(delta: &Delta, width: Option<usize>) -> String {
        let mut out = Vec::new();
        write_delta_text(delta, width, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// Rust grown by 1,500 lines, Python shrunk by 500 and C unchanged.
    fn grown(unit: Unit, detailed: bool) -> Delta {
        delta(
            vec![
                found(".", "Rust", 10_500),
                found(".", "Python", 501),
                found(".", "C", 7),
            ],
            vec![
                found(".", "Rust", 12_000),
                found(".", "Python", 1),
                found(".", "C", 7),
            ],
            unit,
            detailed,
        )
    }

    #[test]
    fn a_comparison_signs_each_change_and_draws_its_share() {
        let quarter = "█".repeat(BAR_WIDTH / 4);
        assert_eq!(
            delta_text(&grown(Unit::Lines, false), None),
            format!(
                "Rust    +1,500 lines  {}\n\
                 Python    -500 lines  {quarter}\n\
                 C            0 lines\n\
                 \n\
                 Since   v1 at 1a2b3c4, 2026-11-28\n\
                 Total   +1,000 lines\n\
                 Files   none changed\n",
                quarter.repeat(3)
            )
        );
    }

    #[test]
    fn the_closing_lines_start_nearer_when_the_labels_are_too_wide() {
        let mut delta = delta(
            vec![found(".", "Rust", 1)],
            vec![found(".", "Rust", 3)],
            Unit::Lines,
            false,
        );
        if let ChangeBreakdown::Languages(rows) = &mut delta.breakdown {
            rows[0].name = "A language with a long name";
        }
        let since = "v1 at 1a2b3c4, 2026-11-28";
        // Under the bars while that fits, as far as the widest label.
        let width = "A language with a long name  ".len() + since.len();
        let text = delta_text(&delta, Some(width));
        assert!(
            text.contains(&format!("\nSince{}{since}\n", " ".repeat(24))),
            "{text}"
        );
        let text = delta_text(&delta, Some(width - 1));
        assert!(
            text.ends_with(&format!(
                "\n\nSince  {since}\nTotal  +2 lines\nFiles  none changed\n"
            )),
            "{text}"
        );
        assert!(
            text.starts_with("A language with a long name  +2 lines  █"),
            "{text}"
        );
    }

    #[test]
    fn a_detailed_comparison_adds_both_sides() {
        let text = delta_text(
            &delta(
                vec![found(".", "Rust", 1_000)],
                vec![found(".", "Rust", 999), found(".", "Go", 1)],
                Unit::Lines,
                true,
            ),
            None,
        );
        let half = "█".repeat(BAR_WIDTH / 2);
        assert_eq!(
            text,
            format!(
                "Go     +1 line   {half}{pad}      0 →   1\n\
                 Rust   -1 line   {half}{pad}  1,000 → 999\n\
                 \n\
                 Since  v1 at 1a2b3c4, 2026-11-28\n\
                 Total  0 lines, 1,000 → 1,000\n\
                 Files  none changed\n",
                pad = " ".repeat(BAR_WIDTH / 2)
            )
        );
        // By bytes, both the changes and the sides are bytes.
        let text = delta_text(&grown(Unit::Bytes, true), None);
        let first = text.lines().next().unwrap();
        assert_eq!(
            first,
            format!(
                "Rust    +15,000 bytes  {}        105,000 → 120,000",
                "█".repeat(18)
            )
        );
        assert!(
            text.contains("\nTotal   +10,000 bytes, 110,080 → 120,080\n"),
            "{text}"
        );
    }

    #[test]
    fn a_narrow_comparison_drops_the_sides_then_shrinks_the_bars() {
        let delta = grown(Unit::Lines, true);
        let wide = delta_text(&delta, None);
        let first = |text: &str| text.lines().next().unwrap().to_owned();
        let bar = "█".repeat(18);
        let sides = format!("Rust    +1,500 lines  {bar}        10,500 → 12,000");
        assert_eq!(first(&wide), sides);
        let fits = sides.width();
        assert_eq!(delta_text(&delta, Some(fits)), wide);
        let narrower = delta_text(&delta, Some(fits - 1));
        assert_eq!(first(&narrower), format!("Rust    +1,500 lines  {bar}"));
        // The bars keep their width until the line itself has to give.
        let plain = "Rust    +1,500 lines  ".len() + BAR_WIDTH;
        assert_eq!(delta_text(&delta, Some(plain)), narrower);
        let lines = |width| {
            let text = delta_text(&delta, Some(width));
            text.lines().take(3).map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(
            lines(plain - 4)[0],
            format!("Rust    +1,500 lines  {}", "█".repeat(15))
        );
        assert!(
            lines(plain - 4)
                .iter()
                .all(|line| line.width() <= plain - 4)
        );
        assert_eq!(
            lines(10)[0],
            format!("Rust    +1,500 lines  {}", "█".repeat(6))
        );
    }

    #[test]
    fn a_comparison_counts_the_files_that_changed() {
        let mut delta = grown(Unit::Files, false);
        delta.files.added = 1_200;
        delta.files.renamed = 1;
        delta.change = 1;
        let text = delta_text(&delta, None);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], "C       0 files");
        assert_eq!(lines[5], "Total   +1 file");
        assert_eq!(lines[6], "Files   1,200 added, 1 renamed");
        delta.files.removed = 2;
        delta.files.modified = 3;
        delta.change = -1;
        let text = delta_text(&delta, None);
        assert!(
            text.ends_with(
                "Total   -1 file\nFiles   1,200 added, 2 removed, 3 modified, 1 renamed\n"
            )
        );
    }

    #[test]
    fn a_comparison_with_nothing_to_compare_says_so() {
        let mut delta = delta(Vec::new(), Vec::new(), Unit::Lines, false);
        assert_eq!(
            delta_text(&delta, None),
            "No recognized source files.\n\n\
             Since  v1 at 1a2b3c4, 2026-11-28\n\
             Total  0 lines\n\
             Files  none changed\n"
        );
        // A commit given by its id is not named twice.
        delta.reference = reference("1a2b3c");
        assert!(delta_text(&delta, None).contains("Since  1a2b3c4, 2026-11-28\n"));
    }

    /// A trend of `points`, each the reference's name, if it is a commit,
    /// and its lines of Rust.
    fn trend(points: &[(Option<&str>, u64)]) -> Trend {
        let selection = Selection::default();
        let point = |&(name, lines): &(Option<&str>, u64)| {
            let counts = if lines > 0 {
                vec![found(".", "Rust", lines)]
            } else {
                Vec::new()
            };
            TrendPoint::new(name.map(reference), &scan(counts), &selection, false)
        };
        Trend {
            unit: Unit::Lines,
            points: points.iter().map(point).collect(),
            warnings: None,
        }
    }

    #[test]
    fn a_trend_lines_up_each_commit_and_scales_to_the_largest() {
        let trend = trend(&[
            (Some("v0.1.0"), 0),
            (Some("v0.2.0"), 6_000),
            (Some("main"), 12_000),
            (None, 9_001),
        ]);
        let text = |width| {
            let mut out = Vec::new();
            write_trend_text(&trend, width, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let half = "█".repeat(BAR_WIDTH / 2);
        let wide = format!(
            "v0.1.0  2026-11-28       0 lines\n\
             v0.2.0  2026-11-28   6,000 lines  +6,000  {half}\n\
             main    2026-11-28  12,000 lines  +6,000  {half}{half}\n\
             now                  9,001 lines  -2,999  {}\n",
            "█".repeat(18)
        );
        assert_eq!(text(None), wide);
        let fits = "main    2026-11-28  12,000 lines  +6,000  ".len() + BAR_WIDTH;
        assert_eq!(text(Some(fits)), wide);
        // The bars narrow first, down to their least width.
        let narrow = text(Some(fits - BAR_WIDTH + MIN_BAR_WIDTH));
        assert_eq!(
            narrow.lines().nth(2).unwrap(),
            format!(
                "main    2026-11-28  12,000 lines  +6,000  {}",
                "█".repeat(MIN_BAR_WIDTH)
            )
        );
        // Then the days go, which gives the bars their room back.
        let narrower = text(Some(fits - BAR_WIDTH + MIN_BAR_WIDTH - 1));
        assert_eq!(
            narrower.lines().nth(2).unwrap(),
            format!("main    12,000 lines  +6,000  {}", "█".repeat(19))
        );
        assert_eq!(
            narrower.lines().nth(3).unwrap(),
            format!(
                "now      9,001 lines  -2,999  {}",
                bar(percent(9_001, 12_000), 19)
            )
        );
    }

    #[test]
    fn signed_counts_carry_their_sign_and_agree_in_number() {
        assert_eq!(signed(0), "0");
        assert_eq!(signed(1_234), "+1,234");
        assert_eq!(signed(-1_234_567), "-1,234,567");
        assert_eq!(signed(i64::MIN), "-9,223,372,036,854,775,808");
        assert_eq!(signed_count(1, 3, "line"), " +1 line ");
        assert_eq!(signed_count(-1, 0, "file"), "-1 file ");
        assert_eq!(signed_count(-2, 0, "byte"), "-2 bytes");
        assert_eq!(signed_count(0, 2, "line"), " 0 lines");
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
