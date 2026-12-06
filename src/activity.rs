//! Reading a directory's recent activity from git.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// How many days back the daily counts reach.
const DAYS: usize = 24;

/// How many weeks back the weekly counts, and so the activity, reach.
const WEEKS: usize = 24;

/// Seconds in a day.
const DAY_SECONDS: u64 = 24 * 60 * 60;

/// Seconds in a week.
const WEEK_SECONDS: u64 = 7 * DAY_SECONDS;

/// Recent work on a directory, as git recorded it, on two scales.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Activity {
    /// Commits that changed the directory in each of the latest days,
    /// oldest first, a day being 24 hours counted back from the scan.
    pub daily_commits: Vec<u64>,
    /// Commits that changed the directory in each of the latest weeks,
    /// oldest first, a week being seven days counted back from the scan.
    pub weekly_commits: Vec<u64>,
}

impl Activity {
    /// Sort commits into days and weeks by their age at `now`, leaving out
    /// of each scale any that are older than it reaches. Both are in seconds
    /// since the Unix epoch.
    fn from_commit_times(times: impl IntoIterator<Item = u64>, now: u64) -> Activity {
        let mut activity = Activity {
            daily_commits: vec![0; DAYS],
            weekly_commits: vec![0; WEEKS],
        };
        for time in times {
            // A commit dated after `now`, by a skewed clock, counts as new.
            let age = now.saturating_sub(time);
            tally(&mut activity.daily_commits, age / DAY_SECONDS);
            tally(&mut activity.weekly_commits, age / WEEK_SECONDS);
        }
        activity
    }
}

/// Count one commit in `periods`, which are oldest first, `age` periods
/// back from the last, unless that is further back than they reach.
fn tally(periods: &mut [u64], age: u64) {
    let from_oldest = usize::try_from(age)
        .ok()
        .and_then(|age| periods.len().checked_sub(age + 1));
    if let Some(index) = from_oldest {
        periods[index] += 1;
    }
}

/// Ask git for the recent activity of `root`, or return `None` when git has
/// nothing to say: it is not installed, or `root` is not inside a repository
/// that has commits.
pub fn recent(root: &Path) -> Option<Activity> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let since = now.saturating_sub(WEEKS as u64 * WEEK_SECONDS);
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "log",
            "--format=%ct",
            &format!("--since=@{since}"),
            "--",
            ".",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    // Anything that is not a commit time, such as signature output that the
    // user's configuration adds, is skipped.
    let times = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect::<Vec<u64>>();
    Some(Activity::from_commit_times(times, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_commits_into_days_and_weeks_oldest_first() {
        let now = 1_000 * WEEK_SECONDS;
        let times = [
            now,
            now - 1,
            now - DAY_SECONDS,
            now - WEEK_SECONDS + 1,
            now - WEEK_SECONDS,
            now - (WEEKS as u64 - 1) * WEEK_SECONDS,
        ];
        let activity = Activity::from_commit_times(times, now);

        let mut weeks = vec![0; WEEKS];
        weeks[0] = 1;
        weeks[WEEKS - 2] = 1;
        weeks[WEEKS - 1] = 4;
        assert_eq!(activity.weekly_commits, weeks);

        let mut days = vec![0; DAYS];
        days[DAYS - 8] = 1;
        days[DAYS - 7] = 1;
        days[DAYS - 2] = 1;
        days[DAYS - 1] = 2;
        assert_eq!(activity.daily_commits, days);
    }

    #[test]
    fn leaves_out_of_each_scale_commits_older_than_it_reaches() {
        let now = 1_000 * WEEK_SECONDS;
        let times = [
            now - DAYS as u64 * DAY_SECONDS,
            now - WEEKS as u64 * WEEK_SECONDS,
            0,
        ];
        let activity = Activity::from_commit_times(times, now);
        assert_eq!(activity.daily_commits, vec![0; DAYS]);
        assert_eq!(activity.weekly_commits.iter().sum::<u64>(), 1);
    }

    #[test]
    fn counts_a_commit_from_the_future_in_the_latest_day_and_week() {
        let activity = Activity::from_commit_times([5_000], 10);
        assert_eq!(activity.daily_commits[DAYS - 1], 1);
        assert_eq!(activity.weekly_commits[WEEKS - 1], 1);
    }
}
