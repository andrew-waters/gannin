//! CI (GitHub Actions) metrics over runs the caller has already fetched and
//! filtered: outcomes, percentiles, duration bands, day and week buckets and
//! per-repo stats.
//!
//! Instants are seconds since the Unix epoch. Days and weeks are those of the
//! time zone passed in, with weeks starting on Monday (ISO 8601).

use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeDelta, TimeZone, Utc};
use std::collections::{BTreeMap, HashMap};

#[cfg(feature = "ffi")]
mod ffi;

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

/// How a run or job ended, grouped for rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Outcome {
    Success,
    /// Including timeouts and startup failures.
    Failure,
    Cancelled,
    /// Everything that didn't really run.
    Skipped,
    /// Not completed yet.
    Running,
}

/// The outcome of GitHub's `status` and `conclusion`.
pub fn outcome(status: &str, conclusion: Option<&str>) -> Outcome {
    if status != "completed" {
        return Outcome::Running;
    }
    match conclusion {
        Some("success") => Outcome::Success,
        Some("failure" | "timed_out" | "startup_failure") => Outcome::Failure,
        Some("cancelled") => Outcome::Cancelled,
        _ => Outcome::Skipped,
    }
}

/// Wall-clock seconds from start to last update, for completed runs that ran.
pub fn duration(outcome: Outcome, started: Option<f64>, updated: f64) -> Option<f64> {
    if matches!(outcome, Outcome::Running | Outcome::Skipped) {
        return None;
    }
    let seconds = updated - started?;
    (seconds >= 0.0).then_some(seconds)
}

/// Passed only after being re-run.
pub fn passed_on_retry(outcome: Outcome, attempt: i64) -> bool {
    outcome == Outcome::Success && attempt > 1
}

/// What the aggregates read of a run.
pub trait Run {
    /// `owner/name`.
    fn repo(&self) -> &str;
    fn outcome(&self) -> Outcome;
    fn attempt(&self) -> i64;
    fn created(&self) -> f64;
    fn duration(&self) -> Option<f64>;
}

impl<T: Run + ?Sized> Run for &T {
    fn repo(&self) -> &str {
        (**self).repo()
    }
    fn outcome(&self) -> Outcome {
        (**self).outcome()
    }
    fn attempt(&self) -> i64 {
        (**self).attempt()
    }
    fn created(&self) -> f64 {
        (**self).created()
    }
    fn duration(&self) -> Option<f64> {
        (**self).duration()
    }
}

/// Median, p75 and p90, interpolating between the two nearest values.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Percentiles {
    pub median: Option<f64>,
    pub p75: Option<f64>,
    pub p90: Option<f64>,
    pub count: u32,
}

impl Percentiles {
    pub fn new(mut values: Vec<f64>) -> Self {
        values.sort_by(f64::total_cmp);
        Self {
            median: percentile(&values, 0.5),
            p75: percentile(&values, 0.75),
            p90: percentile(&values, 0.9),
            count: values.len() as u32,
        }
    }
}

/// The `p` (0 to 1) percentile of `sorted`, or `None` when it's empty.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = p * (sorted.len() - 1) as f64;
    let (lower, upper) = (rank.floor() as usize, rank.ceil() as usize);
    Some(sorted[lower] + (sorted[upper] - sorted[lower]) * (rank - lower as f64))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct OutcomeCounts {
    pub succeeded: u32,
    pub failed: u32,
    pub cancelled: u32,
    pub skipped: u32,
    pub running: u32,
}

impl OutcomeCounts {
    pub fn of(outcomes: impl IntoIterator<Item = Outcome>) -> Self {
        let mut counts = Self::default();
        for outcome in outcomes {
            match outcome {
                Outcome::Success => counts.succeeded += 1,
                Outcome::Failure => counts.failed += 1,
                Outcome::Cancelled => counts.cancelled += 1,
                Outcome::Skipped => counts.skipped += 1,
                Outcome::Running => counts.running += 1,
            }
        }
        counts
    }

    /// Runs that did something: everything but skipped.
    pub fn ran(&self) -> u32 {
        self.succeeded + self.failed + self.cancelled + self.running
    }

    /// Failed out of those that passed or failed.
    pub fn failure_rate(&self) -> Option<f64> {
        let decided = self.succeeded + self.failed;
        (decided > 0).then(|| f64::from(self.failed) / f64::from(decided))
    }

    pub fn success_rate(&self) -> Option<f64> {
        self.failure_rate().map(|rate| 1.0 - rate)
    }
}

/// Upper bounds, in seconds, of every duration band but the last.
pub const HISTOGRAM_BOUNDS: [f64; 5] = [60.0, 300.0, 600.0, 1200.0, 3600.0];
pub const HISTOGRAM_LABELS: [&str; 6] = ["60s", "5min", "10min", "20min", "60min", "60min+"];

/// The band a duration falls in; a bound belongs to the band below it.
pub fn duration_band(seconds: f64) -> usize {
    HISTOGRAM_BOUNDS.iter().position(|bound| seconds <= *bound).unwrap_or(HISTOGRAM_BOUNDS.len())
}

/// How many durations fall in each band.
pub fn histogram(durations: impl IntoIterator<Item = f64>) -> [u32; 6] {
    let mut counts = [0; 6];
    for duration in durations {
        counts[duration_band(duration)] += 1;
    }
    counts
}

/// The headline measures over some runs.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PeriodSummary {
    pub runs: u32,
    pub run_time: f64,
    pub counts: OutcomeCounts,
    pub duration: Percentiles,
}

impl PeriodSummary {
    pub fn new<R: Run>(runs: &[R]) -> Self {
        let durations: Vec<f64> = runs.iter().filter_map(Run::duration).collect();
        Self {
            runs: runs.len() as u32,
            run_time: total(&durations),
            counts: OutcomeCounts::of(runs.iter().map(Run::outcome)),
            duration: Percentiles::new(durations),
        }
    }
}

/// A sum that is `0.0`, never `-0.0`, when empty.
fn total(values: &[f64]) -> f64 {
    values.iter().fold(0.0, |sum, value| sum + value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Granularity {
    Day,
    Week,
}

impl Granularity {
    /// The first day of the period `date` is in.
    pub fn start_of(self, date: NaiveDate) -> NaiveDate {
        match self {
            Granularity::Day => date,
            Granularity::Week => date - TimeDelta::days(i64::from(date.weekday().num_days_from_monday())),
        }
    }

    pub fn next(self, start: NaiveDate) -> NaiveDate {
        match self {
            Granularity::Day => start + Days::new(1),
            Granularity::Week => start + Days::new(7),
        }
    }
}

fn utc(instant: f64) -> DateTime<Utc> {
    let seconds = instant.floor();
    DateTime::from_timestamp(seconds as i64, ((instant - seconds) * 1e9) as u32).unwrap_or(DateTime::UNIX_EPOCH)
}

/// The day an instant falls on in `tz`.
pub fn local_date<Tz: TimeZone>(instant: f64, tz: &Tz) -> NaiveDate {
    utc(instant).with_timezone(tz).date_naive()
}

/// The instant of a wall-clock time in `tz`: the first of the two where clocks
/// went back over it, and an hour on where they skipped it.
fn resolve<Tz: TimeZone>(local: NaiveDateTime, tz: &Tz) -> f64 {
    let time = tz
        .from_local_datetime(&local)
        .earliest()
        .or_else(|| tz.from_local_datetime(&(local + TimeDelta::hours(1))).earliest());
    match time {
        Some(time) => time.timestamp() as f64 + f64::from(time.timestamp_subsec_nanos()) / 1e9,
        None => local.and_utc().timestamp() as f64,
    }
}

/// When `date` begins in `tz`.
pub fn start_of_day<Tz: TimeZone>(date: NaiveDate, tz: &Tz) -> f64 {
    resolve(date.and_time(NaiveTime::MIN), tz)
}

/// The same wall-clock time `days` calendar days before `instant`, which is
/// not always `days` × 24 hours earlier. Where that time happens twice, it is
/// the one at `instant`'s offset from UTC, as Foundation counts.
pub fn days_before<Tz: TimeZone>(instant: f64, days: u32, tz: &Tz) -> f64 {
    let start = utc(instant).with_timezone(tz);
    let local = start.naive_local() - Days::new(u64::from(days));
    let offset = start.offset().fix();
    match tz.from_local_datetime(&local) {
        LocalResult::Ambiguous(a, b) => {
            let time = if b.offset().fix() == offset { b } else { a };
            time.timestamp() as f64 + f64::from(time.timestamp_subsec_nanos()) / 1e9
        }
        _ => resolve(local, tz),
    }
}

/// A day or week of runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub start: NaiveDate,
    pub counts: OutcomeCounts,
    pub duration: Percentiles,
    pub run_time: f64,
}

/// Runs by the day or week they were created in, one bucket for every period
/// from the one holding `from` to the one holding `to`, empty ones included.
pub fn buckets<R: Run, Tz: TimeZone>(runs: &[R], granularity: Granularity, from: f64, to: f64, tz: &Tz) -> Vec<Bucket> {
    let mut by_start: HashMap<NaiveDate, Vec<&R>> = HashMap::new();
    for run in runs {
        by_start.entry(granularity.start_of(local_date(run.created(), tz))).or_default().push(run);
    }
    let mut out = Vec::new();
    let mut start = granularity.start_of(local_date(from, tz));
    while start_of_day(start, tz) <= to {
        let runs = by_start.get(&start).map(Vec::as_slice).unwrap_or(&[]);
        let summary = PeriodSummary::new(runs);
        out.push(Bucket { start, counts: summary.counts, duration: summary.duration, run_time: summary.run_time });
        start = granularity.next(start);
    }
    out
}

/// The name stacked series past the biggest are summed under.
pub const OTHERS: &str = "Others";

/// Run time per period split by group: the biggest few by name, the rest as
/// [`OTHERS`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stacked {
    /// Biggest first, Others last when there are any.
    pub series: Vec<String>,
    /// Summed run time by period start, then index into `series`. Only the
    /// series with something in that period are present.
    pub points: BTreeMap<NaiveDate, BTreeMap<usize, f64>>,
}

impl Stacked {
    /// `items` are (created, group, duration); at most `top` groups keep a
    /// series of their own.
    pub fn new<S: AsRef<str>, Tz: TimeZone>(items: &[(f64, S, f64)], granularity: Granularity, top: usize, tz: &Tz) -> Self {
        let mut totals: HashMap<&str, f64> = HashMap::new();
        for (_, group, value) in items {
            *totals.entry(group.as_ref()).or_default() += value;
        }
        let mut ranked: Vec<(&str, f64)> = totals.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let mut series: Vec<String> = ranked.iter().take(top).map(|(name, _)| name.to_string()).collect();
        if ranked.len() > top {
            series.push(OTHERS.to_string());
        }
        let index: HashMap<&str, usize> = ranked.iter().take(top).enumerate().map(|(i, (name, _))| (*name, i)).collect();
        let mut points: BTreeMap<NaiveDate, BTreeMap<usize, f64>> = BTreeMap::new();
        for (at, group, value) in items {
            let start = granularity.start_of(local_date(*at, tz));
            let slot = index.get(group.as_ref()).copied().unwrap_or(top);
            *points.entry(start).or_default().entry(slot).or_default() += value;
        }
        Self { series, points }
    }
}

/// One repo's runs in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoSummary {
    pub repo: String,
    pub current: PeriodSummary,
    pub previous: PeriodSummary,
    pub histogram: [u32; 6],
    pub weeks: Vec<Bucket>,
    /// Its share of all the repos' run time.
    pub share: f64,
}

/// A summary per repo with a run in `current`, most run time first. `from` and
/// `to` bound the weekly buckets.
pub fn repo_summaries<R: Run, Tz: TimeZone>(current: &[R], previous: &[R], from: f64, to: f64, tz: &Tz) -> Vec<RepoSummary> {
    fn by_repo<R: Run>(runs: &[R]) -> HashMap<&str, Vec<&R>> {
        let mut grouped: HashMap<&str, Vec<&R>> = HashMap::new();
        for run in runs {
            grouped.entry(run.repo()).or_default().push(run);
        }
        grouped
    }
    let all: Vec<f64> = current.iter().filter_map(Run::duration).collect();
    let run_time = total(&all);
    let before = by_repo(previous);
    let mut repos: Vec<RepoSummary> = by_repo(current)
        .into_iter()
        .map(|(repo, runs)| {
            let summary = PeriodSummary::new(&runs);
            RepoSummary {
                repo: repo.to_string(),
                previous: PeriodSummary::new(before.get(repo).map(Vec::as_slice).unwrap_or(&[])),
                histogram: histogram(runs.iter().filter_map(|run| run.duration())),
                weeks: buckets(&runs, Granularity::Week, from, to, tz),
                share: if run_time > 0.0 { summary.run_time / run_time } else { 0.0 },
                current: summary,
            }
        })
        .collect();
    repos.sort_by(|a, b| b.current.run_time.total_cmp(&a.current.run_time).then_with(|| a.repo.cmp(&b.repo)));
    repos
}

/// Whether every repo's runs reach back to the previous period's start, so
/// that changes on it mean something. `false` with no repos.
pub fn has_previous(covered_from: impl IntoIterator<Item = f64>, previous_start: f64) -> bool {
    let mut repos = covered_from.into_iter().peekable();
    repos.peek().is_some() && repos.all(|covered| covered <= previous_start)
}

/// Runs that are a re-run.
pub fn retried<R: Run>(runs: &[R]) -> u32 {
    runs.iter().filter(|run| run.attempt() > 1).count() as u32
}

/// Runs that passed only on a re-run.
pub fn passed_on_retries<R: Run>(runs: &[R]) -> u32 {
    runs.iter().filter(|run| passed_on_retry(run.outcome(), run.attempt())).count() as u32
}
