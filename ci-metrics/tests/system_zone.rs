//! The system's zone (`chrono::Local`), which both apps count in, must start
//! days where the named zone does, clock changes included.
#![cfg(all(unix, feature = "ffi"))]

use chrono::{Days, Local, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::Tz;
use gannin_ci_metrics::{days_before, local_date, start_of_day};
use std::process::Command;

/// Chile skips midnight, Lord Howe moves by half an hour, London repeats an hour.
const ZONES: [&str; 5] = ["America/Santiago", "Australia/Lord_Howe", "Europe/London", "America/Los_Angeles", "Asia/Kathmandu"];

/// `Local` reads `TZ` once per thread, so each zone gets a process of its own.
#[test]
fn days_start_as_in_the_named_zone() {
    if let Ok(name) = std::env::var("CI_METRICS_ZONE") {
        compare(name.parse().unwrap());
        return;
    }
    for zone in ZONES {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "days_start_as_in_the_named_zone"])
            .env("CI_METRICS_ZONE", zone)
            .env("TZ", zone)
            .status()
            .unwrap();
        assert!(status.success(), "{zone}");
    }
}

fn compare(tz: Tz) {
    let first = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
    for offset in 0..730 {
        let day = first + Days::new(offset);
        assert_eq!(start_of_day(day, &Local), start_of_day(day, &tz), "{tz} {day}");
        for time in [(0, 30), (1, 30), (12, 0), (23, 30)] {
            let wall = day.and_time(NaiveTime::from_hms_opt(time.0, time.1, 0).unwrap());
            let Some(instant) = tz.from_local_datetime(&wall).earliest() else { continue };
            let instant = instant.timestamp() as f64;
            assert_eq!(local_date(instant, &Local), local_date(instant, &tz), "{tz} {wall}");
            assert_eq!(days_before(instant, 7, &Local), days_before(instant, 7, &tz), "{tz} {wall}");
        }
    }
}
