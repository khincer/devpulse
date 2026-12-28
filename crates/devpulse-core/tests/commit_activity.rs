use chrono::{Datelike, NaiveDate, Weekday};
use devpulse_core::{GitCommitActivity, GitCommitDay};

fn day(value: &str) -> NaiveDate {
    value.parse().unwrap()
}

fn on(activity: &GitCommitActivity, date: &str) -> GitCommitDay {
    activity
        .days
        .iter()
        .find(|entry| entry.date == day(date))
        .cloned()
        .unwrap()
}

#[test]
fn covers_twenty_six_sunday_weeks_ending_today() {
    let monday = GitCommitActivity::count(day("2026-12-28"), [], None);
    assert_eq!(monday.days.len(), 25 * 7 + 2);
    assert_eq!(monday.days[0].date, day("2026-07-05"));
    assert_eq!(monday.days[0].date.weekday(), Weekday::Sun);
    assert_eq!(monday.days.last().unwrap().date, day("2026-12-28"));
    assert!(
        monday
            .days
            .windows(2)
            .all(|pair| pair[1].date == pair[0].date.succ_opt().unwrap())
    );

    let sunday = GitCommitActivity::count(day("2026-12-27"), [], None);
    assert_eq!(sunday.days.len(), 25 * 7 + 1);
    let saturday = GitCommitActivity::count(day("2027-01-02"), [], None);
    assert_eq!(saturday.days.len(), 26 * 7);
}

#[test]
fn counts_unsorted_dates_and_ignores_days_outside_the_range() {
    let activity = GitCommitActivity::count(
        day("2026-12-28"),
        [
            day("2026-12-28"),
            day("2026-07-05"),
            day("2026-12-28"),
            day("2026-07-04"),
            day("2026-12-29"),
        ],
        None,
    );
    assert_eq!(on(&activity, "2026-12-28").commits, 2);
    assert_eq!(on(&activity, "2026-07-05").commits, 1);
    assert_eq!(activity.days.iter().map(|d| d.commits).sum::<u32>(), 3);
    assert!(activity.days.iter().all(|d| d.complete));
}

#[test]
fn separates_days_without_commits_from_days_missing_in_a_shallow_clone() {
    let activity = GitCommitActivity::count(
        day("2026-12-28"),
        [day("2026-12-20"), day("2026-12-22")],
        Some(day("2026-12-20")),
    );
    let missing = on(&activity, "2026-12-19");
    assert_eq!((missing.commits, missing.complete), (0, false));
    let boundary = on(&activity, "2026-12-20");
    assert_eq!((boundary.commits, boundary.complete), (1, false));
    let quiet = on(&activity, "2026-12-21");
    assert_eq!((quiet.commits, quiet.complete), (0, true));
}
