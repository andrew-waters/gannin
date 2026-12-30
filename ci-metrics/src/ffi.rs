//! The Swift face of the library: the same calculations over owned values, with
//! time zones by IANA name and period starts as instants.

use crate::{Granularity, Outcome, OutcomeCounts, Percentiles, PeriodSummary};
use chrono::{FixedOffset, NaiveDate, TimeZone};
use chrono_tz::Tz;

/// A named zone, or a fixed offset such as Foundation's `GMT+0530`. Anything
/// else is read as UTC.
#[derive(Clone, Copy)]
enum Zone {
    Named(Tz),
    Fixed(FixedOffset),
}

impl Zone {
    fn new(name: &str) -> Self {
        if let Ok(tz) = name.parse::<Tz>() {
            return Zone::Named(tz);
        }
        let offset = name.strip_prefix("GMT").and_then(|rest| {
            let sign = if rest.starts_with('-') { -1 } else { 1 };
            let digits = rest.get(1..)?;
            let hours: i32 = digits.get(..2)?.parse().ok()?;
            let minutes: i32 = digits.get(2..4)?.parse().ok()?;
            FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))
        });
        offset.map(Zone::Fixed).unwrap_or(Zone::Named(Tz::UTC))
    }
}

/// Runs `$body` with `$tz` bound to the zone's concrete `TimeZone`.
macro_rules! in_zone {
    ($name:expr, $tz:ident => $body:expr) => {
        match Zone::new(&$name) {
            Zone::Named($tz) => $body,
            Zone::Fixed($tz) => $body,
        }
    };
}

/// A run as fetched. Its outcome and duration are worked out here, so that
/// passing runs across costs no call per run.
#[derive(uniffi::Record)]
pub struct CiRun {
    pub repo: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub attempt: i64,
    pub created: f64,
    pub started: Option<f64>,
    pub updated: f64,
}

impl crate::Run for CiRun {
    fn repo(&self) -> &str {
        &self.repo
    }
    fn outcome(&self) -> Outcome {
        crate::outcome(&self.status, self.conclusion.as_deref())
    }
    fn attempt(&self) -> i64 {
        self.attempt
    }
    fn created(&self) -> f64 {
        self.created
    }
    fn duration(&self) -> Option<f64> {
        crate::duration(crate::Run::outcome(self), self.started, self.updated)
    }
}

/// The durations of the runs that have one, in the order given.
#[uniffi::export]
fn ci_durations(runs: Vec<CiRun>) -> Vec<f64> {
    runs.iter().filter_map(crate::Run::duration).collect()
}

#[derive(uniffi::Record)]
pub struct CiBucket {
    /// Midnight at the start of the day or week.
    pub start: f64,
    pub counts: OutcomeCounts,
    pub duration: Percentiles,
    pub run_time: f64,
}

fn bucket<T: TimeZone>(bucket: crate::Bucket, tz: &T) -> CiBucket {
    CiBucket {
        start: crate::start_of_day(bucket.start, tz),
        counts: bucket.counts,
        duration: bucket.duration,
        run_time: bucket.run_time,
    }
}

#[derive(uniffi::Record)]
pub struct CiStackedItem {
    pub at: f64,
    pub group: String,
    pub duration: f64,
}

#[derive(uniffi::Record)]
pub struct CiStackedPoint {
    pub start: f64,
    pub series: String,
    pub value: f64,
}

#[derive(uniffi::Record)]
pub struct CiStacked {
    pub series: Vec<String>,
    pub points: Vec<CiStackedPoint>,
}

#[derive(uniffi::Record)]
pub struct CiRepo {
    pub repo: String,
    pub current: PeriodSummary,
    pub previous: PeriodSummary,
    pub histogram: Vec<u32>,
    pub weeks: Vec<CiBucket>,
    pub share: f64,
}

#[uniffi::export]
fn ci_outcome(status: &str, conclusion: Option<String>) -> Outcome {
    crate::outcome(status, conclusion.as_deref())
}

#[uniffi::export]
fn ci_duration(outcome: Outcome, started: Option<f64>, updated: f64) -> Option<f64> {
    crate::duration(outcome, started, updated)
}

#[uniffi::export]
fn ci_passed_on_retry(outcome: Outcome, attempt: i64) -> bool {
    crate::passed_on_retry(outcome, attempt)
}

#[uniffi::export]
fn ci_percentiles(values: Vec<f64>) -> Percentiles {
    Percentiles::new(values)
}

#[uniffi::export]
fn ci_outcome_counts(outcomes: Vec<Outcome>) -> OutcomeCounts {
    OutcomeCounts::of(outcomes)
}

#[uniffi::export]
fn ci_ran(counts: OutcomeCounts) -> u32 {
    counts.ran()
}

#[uniffi::export]
fn ci_failure_rate(counts: OutcomeCounts) -> Option<f64> {
    counts.failure_rate()
}

#[uniffi::export]
fn ci_success_rate(counts: OutcomeCounts) -> Option<f64> {
    counts.success_rate()
}

#[uniffi::export]
fn ci_histogram_labels() -> Vec<String> {
    crate::HISTOGRAM_LABELS.map(String::from).to_vec()
}

#[uniffi::export]
fn ci_histogram_bounds() -> Vec<f64> {
    crate::HISTOGRAM_BOUNDS.to_vec()
}

#[uniffi::export]
fn ci_duration_band(seconds: f64) -> u32 {
    crate::duration_band(seconds) as u32
}

#[uniffi::export]
fn ci_histogram(durations: Vec<f64>) -> Vec<u32> {
    crate::histogram(durations).to_vec()
}

#[uniffi::export]
fn ci_period_summary(runs: Vec<CiRun>) -> PeriodSummary {
    PeriodSummary::new(&runs)
}

#[uniffi::export]
fn ci_buckets(runs: Vec<CiRun>, granularity: Granularity, from: f64, to: f64, time_zone: String) -> Vec<CiBucket> {
    in_zone!(time_zone, tz => crate::buckets(&runs, granularity, from, to, &tz).into_iter().map(|b| bucket(b, &tz)).collect())
}

#[uniffi::export]
fn ci_others() -> String {
    crate::OTHERS.to_string()
}

#[uniffi::export]
fn ci_stacked(items: Vec<CiStackedItem>, granularity: Granularity, top: u32, time_zone: String) -> CiStacked {
    let items: Vec<(f64, String, f64)> = items.into_iter().map(|item| (item.at, item.group, item.duration)).collect();
    in_zone!(time_zone, tz => {
        let stacked = crate::Stacked::new(&items, granularity, top as usize, &tz);
        let points = stacked
            .points
            .iter()
            .flat_map(|(date, values): (&NaiveDate, _)| {
                let start = crate::start_of_day(*date, &tz);
                let series = &stacked.series;
                values.iter().map(move |(slot, value)| CiStackedPoint { start, series: series[*slot].clone(), value: *value })
            })
            .collect();
        CiStacked { points, series: stacked.series }
    })
}

#[uniffi::export]
fn ci_repo_summaries(current: Vec<CiRun>, previous: Vec<CiRun>, from: f64, to: f64, time_zone: String) -> Vec<CiRepo> {
    in_zone!(time_zone, tz => crate::repo_summaries(&current, &previous, from, to, &tz)
        .into_iter()
        .map(|repo| CiRepo {
            repo: repo.repo,
            current: repo.current,
            previous: repo.previous,
            histogram: repo.histogram.to_vec(),
            weeks: repo.weeks.into_iter().map(|b| bucket(b, &tz)).collect(),
            share: repo.share,
        })
        .collect())
}

#[uniffi::export]
fn ci_has_previous(covered_from: Vec<f64>, previous_start: f64) -> bool {
    crate::has_previous(covered_from, previous_start)
}

#[uniffi::export]
fn ci_retried(runs: Vec<CiRun>) -> u32 {
    crate::retried(&runs)
}

#[uniffi::export]
fn ci_passed_on_retries(runs: Vec<CiRun>) -> u32 {
    crate::passed_on_retries(&runs)
}
