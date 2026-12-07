//! A directory's recent activity, as git recorded it.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::{Problem, commit_times, head, probe, run};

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
    /// No commits in any day or week.
    pub fn without_commits() -> Activity {
        Activity {
            daily_commits: vec![0; DAYS],
            weekly_commits: vec![0; WEEKS],
        }
    }

    /// Sort commits into days and weeks by their age at `now`, both in
    /// seconds since the Unix epoch, leaving out of each scale any that are
    /// older than it reaches.
    fn from_commit_times(times: impl IntoIterator<Item = u64>, now: u64) -> Activity {
        let mut activity = Activity::without_commits();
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

/// Ask git for the recent activity of `dir`: the commits reachable from
/// HEAD that changed anything under it.
pub fn recent(dir: &Path) -> Result<Activity, Problem> {
    probe(dir, &[])?;
    head(dir, &[])?.ok_or(Problem::NoCommits)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let since = now.saturating_sub(WEEKS as u64 * WEEK_SECONDS);
    let since = format!("--since=@{since}");
    let stdout = run(dir, &["log", "--format=%ct", &since, "--", "."])?;
    Ok(Activity::from_commit_times(commit_times(&stdout), now))
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{self, commit_all};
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
    fn a_commit_enters_the_older_half_of_the_weeks_at_half_their_reach() {
        let now = 1_000 * WEEK_SECONDS;
        let half = WEEKS as u64 / 2 * WEEK_SECONDS;
        let weeks = |time| Activity::from_commit_times([time], now).weekly_commits;
        assert_eq!(weeks(now - half + 1)[WEEKS / 2], 1);
        assert_eq!(weeks(now - half)[WEEKS / 2 - 1], 1);
    }

    #[test]
    fn counts_a_commit_from_the_future_in_the_latest_day_and_week() {
        let activity = Activity::from_commit_times([5_000], 10);
        assert_eq!(activity.daily_commits[DAYS - 1], 1);
        assert_eq!(activity.weekly_commits[WEEKS - 1], 1);
    }

    #[test]
    fn without_commits_every_period_is_zero() {
        let activity = Activity::without_commits();
        assert_eq!(activity.daily_commits, [0; DAYS]);
        assert_eq!(activity.weekly_commits, [0; WEEKS]);
    }

    /// Seconds since the Unix epoch, now.
    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    #[test]
    fn counts_the_commits_under_the_directory() {
        let Some(dir) = fixture::repository(&[("a.rs", "1\n"), ("sub/b.rs", "1\n")]) else {
            return;
        };
        let root = dir.path();
        commit_all(root, now() - 3 * DAY_SECONDS);
        fixture::write(root, &[("a.rs", "2\n")]);
        commit_all(root, now() - DAY_SECONDS / 2);
        let total = |dir: &Path| {
            let activity = recent(dir).unwrap();
            activity.weekly_commits.iter().sum::<u64>()
        };
        assert_eq!(total(root), 2);
        assert_eq!(total(&root.join("sub")), 1);
    }

    #[test]
    fn an_empty_repository_has_no_commits_and_no_repository_no_activity() {
        if let Some(dir) = fixture::repository(&[("a.rs", "1\n")]) {
            assert_eq!(recent(dir.path()), Err(Problem::NoCommits));
        }
        if let Some(dir) = fixture::outside_any_repository() {
            assert_eq!(recent(dir.path()), Err(Problem::NotARepository));
        }
    }

    #[test]
    fn a_recent_commit_behind_an_older_one_is_missed() {
        // Dated out of order: a commit from two days ago whose child is
        // from 300 days ago. Git stops walking at the old child.
        let Some(dir) = fixture::repository(&[]) else {
            return;
        };
        let root = dir.path();
        for (i, days_ago) in [400, 2, 300, 1].into_iter().enumerate() {
            fixture::write(root, &[("a.rs", &i.to_string())]);
            commit_all(root, now() - days_ago * DAY_SECONDS);
        }
        let activity = recent(root).unwrap();
        assert_eq!(activity.daily_commits.iter().sum::<u64>(), 1);
        assert_eq!(activity.daily_commits[DAYS - 2], 1);
    }
}
