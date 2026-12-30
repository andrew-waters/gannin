//! The results on `fixtures/runs.json`, held in `fixtures/expected.json`,
//! which the Mac app's tests read too. After a change that is meant to move a
//! number, rewrite it with `UPDATE_EXPECTED=1 cargo test`.

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use gannin_ci_metrics::*;
use serde_json::{json, Value};

struct Fixed {
    repo: String,
    outcome: Outcome,
    attempt: i64,
    created: f64,
    duration: Option<f64>,
}

impl Run for Fixed {
    fn repo(&self) -> &str {
        &self.repo
    }
    fn outcome(&self) -> Outcome {
        self.outcome
    }
    fn attempt(&self) -> i64 {
        self.attempt
    }
    fn created(&self) -> f64 {
        self.created
    }
    fn duration(&self) -> Option<f64> {
        self.duration
    }
}

fn instant(value: &Value) -> Option<f64> {
    value.as_str().map(|s| DateTime::parse_from_rfc3339(s).unwrap().timestamp() as f64)
}

fn counts(c: OutcomeCounts) -> Value {
    json!([c.succeeded, c.failed, c.cancelled, c.skipped, c.running])
}

fn percentiles(p: &Percentiles) -> Value {
    json!([p.median, p.p75, p.p90, p.count])
}

fn summary(s: &PeriodSummary) -> Value {
    json!({ "runs": s.runs, "runTime": s.run_time, "counts": counts(s.counts), "duration": percentiles(&s.duration) })
}

/// Only the periods with runs, and how many there are in all.
fn periods<T: TimeZone>(runs: &[&Fixed], granularity: Granularity, from: f64, to: f64, tz: &T) -> Value {
    let all = buckets(runs, granularity, from, to, tz);
    let used: Vec<Value> = all
        .iter()
        .filter(|b| b.counts != OutcomeCounts::default())
        .map(|b| json!([start_of_day(b.start, tz), counts(b.counts), b.run_time, percentiles(&b.duration)]))
        .collect();
    json!({ "count": all.len(), "used": used })
}

fn results(fixture: &Value) -> Value {
    let runs: Vec<Fixed> = fixture["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let outcome = outcome(r["status"].as_str().unwrap(), r["conclusion"].as_str());
            Fixed {
                repo: r["repo"].as_str().unwrap().to_string(),
                outcome,
                attempt: r["attempt"].as_i64().unwrap(),
                created: instant(&r["created"]).unwrap(),
                duration: duration(outcome, instant(&r["started"]), instant(&r["updated"]).unwrap()),
            }
        })
        .collect();
    let covered: Vec<f64> = fixture["coveredFrom"].as_object().unwrap().values().filter_map(instant).collect();
    let mut cases = Vec::new();
    for zone in fixture["zones"].as_array().unwrap() {
        let tz: Tz = zone.as_str().unwrap().parse().unwrap();
        for now in fixture["nows"].as_array().unwrap() {
            for days in fixture["days"].as_array().unwrap() {
                let (to, days) = (instant(now).unwrap(), days.as_u64().unwrap() as u32);
                let from = days_before(to, days, &tz);
                let previous_from = days_before(from, days, &tz);
                let current: Vec<&Fixed> = runs.iter().filter(|r| r.created >= from && r.created < to).collect();
                let previous: Vec<&Fixed> = runs.iter().filter(|r| r.created >= previous_from && r.created < from).collect();
                let items: Vec<(f64, &str, f64)> = current.iter().filter_map(|r| Some((r.created, r.repo.as_str(), r.duration?))).collect();
                let stacked = Stacked::new(&items, Granularity::Week, 2, &tz);
                let points: Vec<Value> = stacked
                    .points
                    .iter()
                    .flat_map(|(date, values)| {
                        let (start, series) = (start_of_day(*date, &tz), &stacked.series);
                        values.iter().map(move |(slot, value)| json!([start, series[*slot], value]))
                    })
                    .collect();
                let repos: Vec<Value> = repo_summaries(&current, &previous, from, to, &tz)
                    .iter()
                    .map(|r| json!({ "repo": r.repo, "current": summary(&r.current), "previous": summary(&r.previous), "histogram": r.histogram, "share": r.share }))
                    .collect();
                cases.push(json!({
                    "zone": zone, "now": now, "days": days, "from": from, "previousFrom": previous_from,
                    "current": summary(&PeriodSummary::new(&current)),
                    "previous": summary(&PeriodSummary::new(&previous)),
                    "hasPrevious": has_previous(covered.iter().copied(), previous_from),
                    "retried": retried(&current),
                    "passedOnRetry": passed_on_retries(&current),
                    "histogram": histogram(current.iter().filter_map(|r| r.duration)),
                    "byDay": periods(&current, Granularity::Day, from, to, &tz),
                    "byWeek": periods(&current, Granularity::Week, from, to, &tz),
                    "stacked": { "series": stacked.series, "points": points },
                    "repos": repos,
                }));
            }
        }
    }
    Value::Array(cases)
}

#[test]
fn matches_the_expected_results() {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures");
    let read = |name: &str| -> Value { serde_json::from_slice(&std::fs::read(format!("{directory}/{name}")).unwrap()).unwrap() };
    let actual = results(&read("runs.json"));
    if std::env::var_os("UPDATE_EXPECTED").is_some() {
        let lines: Vec<String> = actual.as_array().unwrap().iter().map(Value::to_string).collect();
        std::fs::write(format!("{directory}/expected.json"), format!("[\n{}\n]\n", lines.join(",\n"))).unwrap();
    }
    let expected = read("expected.json");
    assert_eq!(expected.as_array().unwrap().len(), actual.as_array().unwrap().len());
    for (expected, actual) in expected.as_array().unwrap().iter().zip(actual.as_array().unwrap()) {
        assert_eq!(expected, actual, "{} {} {}", actual["zone"], actual["now"], actual["days"]);
    }
}
