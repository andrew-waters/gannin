//! What the overview shows of the org's Actions history: the window and the
//! period before it, day and week trends and per-repo stats. The calculations
//! are ci-metrics', shared with the Mac app. Repo exclusions (`OrgConfig`) and
//! default-branch health are left out of the pilot.

use crate::data::{History, WorkflowRun};
use chrono::{DateTime, Local, NaiveDate, Utc};
use gannin_ci_metrics::{self as ci, Run};
pub use gannin_ci_metrics::{Bucket, Granularity, PeriodSummary, HISTOGRAM_LABELS};
use std::collections::HashMap;

/// Runs in each duration band.
pub type Histogram = [u32; 6];

pub trait GranularityLabel {
    /// "Week of 7 Sep" or "7 Sep 2026", for hover lines.
    fn label(self, start: NaiveDate) -> String;
}

impl GranularityLabel for Granularity {
    fn label(self, start: NaiveDate) -> String {
        match self {
            Granularity::Week => format!("Week of {}", start.format("%-d %b")),
            Granularity::Day => start.format("%-d %b %Y").to_string(),
        }
    }
}

pub fn seconds(time: DateTime<Utc>) -> f64 {
    time.timestamp_millis() as f64 / 1000.0
}

pub fn local_date(time: DateTime<Utc>) -> NaiveDate {
    ci::local_date(seconds(time), &Local)
}

/// Run time per period by group: the biggest few by name, the rest as Others.
#[derive(Clone, Default)]
pub struct Stacked {
    /// Biggest first, Others last when there are any.
    pub series: Vec<String>,
    /// A value per series, by period start.
    pub values: HashMap<NaiveDate, Vec<f64>>,
}

impl Stacked {
    pub const OTHERS: &'static str = ci::OTHERS;

    fn new(items: &[(f64, &str, f64)], granularity: Granularity, top: usize) -> Self {
        let stacked = ci::Stacked::new(items, granularity, top, &Local);
        let values = stacked
            .points
            .into_iter()
            .map(|(start, slots)| {
                let mut row = vec![0.0; stacked.series.len()];
                for (slot, value) in slots {
                    row[slot] = value;
                }
                (start, row)
            })
            .collect();
        Self { series: stacked.series, values }
    }
}

/// The charts for one granularity.
#[derive(Clone, Default)]
pub struct Trend {
    pub buckets: Vec<Bucket>,
    pub by_repo: Stacked,
}

#[derive(Clone)]
pub struct RepoStats {
    pub repo: String,
    pub short_name: String,
    pub current: PeriodSummary,
    pub previous: PeriodSummary,
    pub histogram: Histogram,
    pub weeks: Vec<Bucket>,
    /// Its share of the org's run time.
    pub share: f64,
}

pub struct ActionsMetrics {
    pub days: i64,
    pub current: PeriodSummary,
    pub previous: PeriodSummary,
    /// Every repo's runs reach back to the previous period's start.
    pub has_previous: bool,
    pub retried: u32,
    pub passed_on_retry: u32,
    pub repo_count: usize,
    /// By run time, most first.
    pub repos: Vec<RepoStats>,
    pub day: Trend,
    pub week: Trend,
}

impl ActionsMetrics {
    /// `focus`, when given, keeps only those repos: the project's.
    pub fn new(history: &History, days: i64, focus: Option<&[String]>, now: DateTime<Utc>) -> Self {
        let now = seconds(now);
        let calendar_days = u32::try_from(days).unwrap_or(0);
        let window_start = ci::days_before(now, calendar_days, &Local);
        let previous_start = ci::days_before(window_start, calendar_days, &Local);
        let included: Vec<&WorkflowRun> = history
            .runs
            .values()
            .filter(|run| seconds(run.created_at) < now && focus.is_none_or(|repos| repos.contains(&run.repo)))
            .collect();
        let in_window: Vec<&WorkflowRun> = included.iter().copied().filter(|run| seconds(run.created_at) >= window_start).collect();
        let before: Vec<&WorkflowRun> = included
            .iter()
            .copied()
            .filter(|run| seconds(run.created_at) >= previous_start && seconds(run.created_at) < window_start)
            .collect();

        let trend = |granularity: Granularity| {
            let items: Vec<(f64, &str, f64)> = in_window
                .iter()
                .filter_map(|run| Some((seconds(run.created_at), run.short_name(), run.duration()?)))
                .collect();
            Trend {
                buckets: ci::buckets(&in_window, granularity, window_start, now, &Local),
                by_repo: Stacked::new(&items, granularity, 7),
            }
        };

        let repos: Vec<RepoStats> = ci::repo_summaries(&in_window, &before, window_start, now, &Local)
            .into_iter()
            .map(|summary| RepoStats {
                short_name: summary.repo.rsplit('/').next().unwrap_or(&summary.repo).to_string(),
                repo: summary.repo,
                current: summary.current,
                previous: summary.previous,
                histogram: summary.histogram,
                weeks: summary.weeks,
                share: summary.share,
            })
            .collect();

        Self {
            days,
            current: PeriodSummary::new(&in_window),
            previous: PeriodSummary::new(&before),
            has_previous: ci::has_previous(history.repositories.values().map(|repo| seconds(repo.covered_from)), previous_start),
            retried: ci::retried(&in_window),
            passed_on_retry: ci::passed_on_retries(&in_window),
            repo_count: repos.len(),
            repos,
            day: trend(Granularity::Day),
            week: trend(Granularity::Week),
        }
    }

    pub fn trend(&self, granularity: Granularity) -> &Trend {
        match granularity {
            Granularity::Day => &self.day,
            Granularity::Week => &self.week,
        }
    }
}
