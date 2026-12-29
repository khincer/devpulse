use chrono::{Datelike, Days, NaiveDate};
use serde::Serialize;

const WEEKS: u64 = 26;

#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitCommitDay {
    pub date: NaiveDate,
    pub commits: u32,
    /// False when a shallow clone may be missing commits from this day.
    pub complete: bool,
}

/// Commits per day for the last 26 weeks. Weeks start on Sunday and the last one ends today.
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitCommitActivity {
    pub days: Vec<GitCommitDay>,
}

impl GitCommitActivity {
    pub fn first_day(today: NaiveDate) -> NaiveDate {
        let weekday = u64::from(today.weekday().num_days_from_sunday());
        today - Days::new((WEEKS - 1) * 7 + weekday)
    }

    /// `missing_through` is the latest day that a shallow clone may have cut off.
    pub fn count(
        today: NaiveDate,
        commits: impl IntoIterator<Item = NaiveDate>,
        missing_through: Option<NaiveDate>,
    ) -> Self {
        let first = Self::first_day(today);
        let mut days: Vec<_> = first
            .iter_days()
            .take_while(|date| *date <= today)
            .map(|date| GitCommitDay {
                date,
                commits: 0,
                complete: missing_through.is_none_or(|missing| date > missing),
            })
            .collect();
        for date in commits {
            let index = usize::try_from((date - first).num_days()).ok();
            if let Some(day) = index.and_then(|index| days.get_mut(index)) {
                day.commits = day.commits.saturating_add(1);
            }
        }
        Self { days }
    }
}
