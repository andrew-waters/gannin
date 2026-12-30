use chrono::{NaiveDate, TimeZone};
use chrono_tz::Tz;
use gannin_ci_metrics::*;

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn at(tz: Tz, y: i32, m: u32, d: u32, h: u32, min: u32) -> f64 {
    tz.with_ymd_and_hms(y, m, d, h, min, 0).earliest().unwrap().timestamp() as f64
}

struct Ran(f64);

impl Run for Ran {
    fn repo(&self) -> &str {
        "acme/api"
    }
    fn outcome(&self) -> Outcome {
        Outcome::Success
    }
    fn attempt(&self) -> i64 {
        1
    }
    fn created(&self) -> f64 {
        self.0
    }
    fn duration(&self) -> Option<f64> {
        Some(60.0)
    }
}

#[test]
fn empty_input() {
    assert_eq!(Percentiles::new(Vec::new()), Percentiles::default());
    let none: [Ran; 0] = [];
    let summary = PeriodSummary::new(&none);
    assert_eq!((summary.runs, summary.run_time, summary.counts.failure_rate()), (0, 0.0, None));
    assert_eq!(histogram([]), [0; 6]);
    assert!(repo_summaries(&none, &none, 0.0, 0.0, &Tz::UTC).is_empty());
    assert!(!has_previous([], 0.0));
}

#[test]
fn percentiles_interpolate_between_values() {
    let stat = Percentiles::new(vec![40.0, 10.0, 30.0, 20.0]);
    assert_eq!((stat.median, stat.p75, stat.p90), (Some(25.0), Some(32.5), Some(37.0)));
    assert_eq!(Percentiles::new(vec![5.0]).p90, Some(5.0));
}

#[test]
fn a_band_includes_its_upper_bound() {
    assert_eq!(histogram([60.0, 60.5, 300.0, 3600.0, 3601.0]), [1, 2, 0, 0, 1, 1]);
}

#[test]
fn only_success_and_failure_decide_the_rate() {
    use Outcome::*;
    let counts = OutcomeCounts::of([Success, Failure, Cancelled, Skipped, Running]);
    assert_eq!((counts.ran(), counts.failure_rate(), counts.success_rate()), (4, Some(0.5), Some(0.5)));
}

#[test]
fn weeks_start_on_monday_in_the_zone_asked_for() {
    // Sunday 23:30 UTC is already Monday in London on summer time.
    let instant = at(Tz::UTC, 2026, 3, 29, 23, 30);
    let week = |tz: Tz| Granularity::Week.start_of(local_date(instant, &tz));
    assert_eq!(week(Tz::UTC), date(2026, 3, 23));
    assert_eq!(week(Tz::Europe__London), date(2026, 3, 30));
    assert_eq!(week(Tz::America__Los_Angeles), date(2026, 3, 23));
}

#[test]
fn a_skipped_midnight_does_not_shift_later_days() {
    // Santiago's clocks went from 00:00 to 01:00 on 6 September 2026.
    let tz = Tz::America__Santiago;
    let runs = [Ran(at(tz, 2026, 9, 7, 12, 0))];
    let days = buckets(&runs, Granularity::Day, at(tz, 2026, 9, 5, 12, 0), at(tz, 2026, 9, 8, 12, 0), &tz);
    assert_eq!(days.iter().map(|b| b.counts.succeeded).collect::<Vec<_>>(), [0, 0, 1, 0]);
    assert_eq!(start_of_day(date(2026, 9, 7), &tz), at(tz, 2026, 9, 7, 0, 0));
}

#[test]
fn days_before_keeps_the_wall_clock_time_across_clock_changes() {
    let tz = Tz::Europe__London;
    assert_eq!(days_before(at(tz, 2026, 4, 3, 12, 0), 7, &tz), at(tz, 2026, 3, 27, 12, 0));
    // 01:30 on 29 March didn't happen, so it's an hour on.
    assert_eq!(days_before(at(tz, 2026, 4, 5, 1, 30), 7, &tz), at(tz, 2026, 3, 29, 2, 30));
    // 01:30 on 25 October happened twice: from winter time, the second.
    assert_eq!(days_before(at(tz, 2026, 11, 1, 1, 30), 7, &tz), at(Tz::UTC, 2026, 10, 25, 1, 30));
}

#[test]
fn stacked_ties_rank_by_name_and_the_rest_are_others() {
    let items = [(0.0, "web", 5.0), (0.0, "api", 5.0), (0.0, "app", 1.0)];
    let stacked = Stacked::new(&items, Granularity::Day, 2, &Tz::UTC);
    assert_eq!(stacked.series, ["api", "web", OTHERS]);
    assert_eq!(stacked.points[&date(1970, 1, 1)][&2], 1.0);
}
