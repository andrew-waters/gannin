//! Shared date filtering and expanded voice/UI filter specifications for
//! Pull Requests and Issues.

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// Which timestamp on a PR or issue a `DateFilter` checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DateField {
    #[default]
    Updated,
    Created,
    Merged,
    Closed,
}

impl DateField {
    pub const PR_FIELDS: [DateField; 4] = [DateField::Updated, DateField::Created, DateField::Merged, DateField::Closed];
    pub const ISSUE_FIELDS: [DateField; 3] = [DateField::Updated, DateField::Created, DateField::Closed];

    pub fn label(self) -> &'static str {
        match self {
            DateField::Updated => "Updated",
            DateField::Created => "Opened",
            DateField::Merged => "Merged",
            DateField::Closed => "Closed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "updated" | "update" | "touched" | "active" | "activity" => Some(Self::Updated),
            "created" | "opened" | "open" | "added" | "filed" => Some(Self::Created),
            "merged" | "merge" | "landed" | "shipped" => Some(Self::Merged),
            "closed" | "close" | "completed" | "resolved" => Some(Self::Closed),
            _ => None,
        }
    }
}

/// Built-in relative date windows evaluated dynamically against `Utc::now()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatePreset {
    Today,
    Yesterday,
    Last24h,
    Last7d,
    Last14d,
    Last30d,
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    OlderThan7d,
    OlderThan14d,
    OlderThan30d,
}

impl DatePreset {
    /// Presets offered in the PR & Issue Date dropdown menu.
    pub const MENU: [DatePreset; 8] = [
        DatePreset::Today,
        DatePreset::Last7d,
        DatePreset::Last14d,
        DatePreset::Last30d,
        DatePreset::ThisWeek,
        DatePreset::ThisMonth,
        DatePreset::OlderThan7d,
        DatePreset::OlderThan30d,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DatePreset::Today => "Today",
            DatePreset::Yesterday => "Yesterday",
            DatePreset::Last24h => "Last 24 hours",
            DatePreset::Last7d => "Last 7 days",
            DatePreset::Last14d => "Last 14 days",
            DatePreset::Last30d => "Last 30 days",
            DatePreset::ThisWeek => "This week",
            DatePreset::LastWeek => "Last week",
            DatePreset::ThisMonth => "This month",
            DatePreset::LastMonth => "Last month",
            DatePreset::OlderThan7d => "Older than 7d",
            DatePreset::OlderThan14d => "Older than 14d",
            DatePreset::OlderThan30d => "Older than 30d",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match s.as_str() {
            "today" => Some(Self::Today),
            "yesterday" => Some(Self::Yesterday),
            "last_24h" | "24h" | "last_day" | "past_24_hours" | "last_24_hours" => Some(Self::Last24h),
            "last_7d" | "7d" | "last_7_days" | "past_7_days" | "past_week" => Some(Self::Last7d),
            "last_14d" | "14d" | "last_14_days" | "last_2_weeks" | "past_2_weeks" => Some(Self::Last14d),
            "last_30d" | "30d" | "last_30_days" | "past_30_days" | "past_month" => Some(Self::Last30d),
            "this_week" => Some(Self::ThisWeek),
            "last_week" | "previous_week" => Some(Self::LastWeek),
            "this_month" => Some(Self::ThisMonth),
            "last_month" | "previous_month" => Some(Self::LastMonth),
            "older_than_7d" | "older_7d" | "stale" | "over_7_days" => Some(Self::OlderThan7d),
            "older_than_14d" | "older_14d" | "over_14_days" | "over_2_weeks" => Some(Self::OlderThan14d),
            "older_than_30d" | "older_30d" | "over_30_days" | "over_a_month" => Some(Self::OlderThan30d),
            _ => None,
        }
    }

    /// Inclusive `(start, end)` UTC bounds for this preset relative to `now`.
    pub fn bounds(self, now: DateTime<Utc>) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
        let today = now.date_naive();
        let start_of = |d: NaiveDate| Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).unwrap());
        let end_of = |d: NaiveDate| Utc.from_utc_datetime(&d.and_hms_opt(23, 59, 59).unwrap());
        match self {
            DatePreset::Today => (Some(start_of(today)), None),
            DatePreset::Yesterday => {
                let y = today - Duration::days(1);
                (Some(start_of(y)), Some(end_of(y)))
            }
            DatePreset::Last24h => (Some(now - Duration::hours(24)), None),
            DatePreset::Last7d => (Some(now - Duration::days(7)), None),
            DatePreset::Last14d => (Some(now - Duration::days(14)), None),
            DatePreset::Last30d => (Some(now - Duration::days(30)), None),
            DatePreset::ThisWeek => {
                let offset = today.weekday().num_days_from_monday() as i64;
                let monday = today - Duration::days(offset);
                (Some(start_of(monday)), None)
            }
            DatePreset::LastWeek => {
                let offset = today.weekday().num_days_from_monday() as i64;
                let this_monday = today - Duration::days(offset);
                let prev_monday = this_monday - Duration::days(7);
                let prev_sunday = this_monday - Duration::days(1);
                (Some(start_of(prev_monday)), Some(end_of(prev_sunday)))
            }
            DatePreset::ThisMonth => {
                let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
                (Some(start_of(first)), None)
            }
            DatePreset::LastMonth => {
                let (y, m) = if today.month() == 1 { (today.year() - 1, 12) } else { (today.year(), today.month() - 1) };
                let first = NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(today);
                let this_first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
                let last = this_first - Duration::days(1);
                (Some(start_of(first)), Some(end_of(last)))
            }
            DatePreset::OlderThan7d => (None, Some(now - Duration::days(7))),
            DatePreset::OlderThan14d => (None, Some(now - Duration::days(14))),
            DatePreset::OlderThan30d => (None, Some(now - Duration::days(30))),
        }
    }
}

/// A date filter on a PR or issue timestamp (either a dynamic relative preset
/// or explicit inclusive `YYYY-MM-DD` bounds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateFilter {
    #[serde(default)]
    pub field: DateField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<DatePreset>,
    /// Inclusive start date (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Inclusive end date (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

fn parse_ymd(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    let date_part = trimmed.split('T').next().unwrap_or(trimmed);
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()
}

impl DateFilter {
    pub fn from_preset(field: DateField, preset: DatePreset) -> Self {
        Self { field, preset: Some(preset), after: None, before: None }
    }

    pub fn from_parts(
        field: Option<&str>,
        preset: Option<&str>,
        after: Option<&str>,
        before: Option<&str>,
    ) -> Option<Self> {
        let parsed_preset = preset.and_then(DatePreset::parse);
        let parsed_after = after.and_then(parse_ymd).map(|d| d.format("%Y-%m-%d").to_string());
        let parsed_before = before.and_then(parse_ymd).map(|d| d.format("%Y-%m-%d").to_string());
        if parsed_preset.is_none() && parsed_after.is_none() && parsed_before.is_none() {
            return None;
        }
        let parsed_field = field.and_then(DateField::parse).unwrap_or(DateField::Updated);
        Some(Self {
            field: parsed_field,
            preset: parsed_preset,
            after: parsed_after,
            before: parsed_before,
        })
    }

    /// Evaluates whether `ts` falls within this date filter relative to `now`.
    pub fn matches(&self, ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
        let Some(ts) = ts else { return false };
        if let Some(preset) = self.preset {
            let (start, end) = preset.bounds(now);
            if let Some(s) = start {
                if ts < s {
                    return false;
                }
            }
            if let Some(e) = end {
                if ts > e {
                    return false;
                }
            }
        }
        if let Some(after) = self.after.as_deref().and_then(parse_ymd) {
            let start = Utc.from_utc_datetime(&after.and_hms_opt(0, 0, 0).unwrap());
            if ts < start {
                return false;
            }
        }
        if let Some(before) = self.before.as_deref().and_then(parse_ymd) {
            let end = Utc.from_utc_datetime(&before.and_hms_opt(23, 59, 59).unwrap());
            if ts > end {
                return false;
            }
        }
        true
    }

    /// Short human-readable label for toolbar buttons & removable filter chips.
    pub fn label(&self) -> String {
        let field = self.field.label();
        if let Some(preset) = self.preset {
            return format!("{field}: {}", preset.label());
        }
        match (&self.after, &self.before) {
            (Some(a), Some(b)) if a == b => format!("{field}: {a}"),
            (Some(a), Some(b)) => format!("{field}: {a} – {b}"),
            (Some(a), None) => format!("{field}: ≥ {a}"),
            (None, Some(b)) => format!("{field}: ≤ {b}"),
            (None, None) => field.to_string(),
        }
    }
}

/// Complete PR filter + sort specification used by both voice commands and UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrFilterSpec {
    pub state: Option<String>,
    pub author: Option<String>,
    pub reviewer: Option<String>,
    pub requested_of_me: bool,
    pub repo: Option<String>,
    pub status: Option<String>,
    pub checks: Option<String>,
    pub search: Option<String>,
    pub date: Option<DateFilter>,
    pub draft: Option<bool>,
    pub bots: Option<bool>,
    pub stale: Option<bool>,
    pub min_lines: Option<i64>,
    pub max_lines: Option<i64>,
    pub min_files: Option<i64>,
    pub max_files: Option<i64>,
    pub has_linked_issue: Option<bool>,
    pub merged_by: Option<String>,
    pub branch: Option<String>,
    pub sort: Option<String>,
}

/// Complete Issue filter + sort specification used by both voice commands and UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IssueFilterSpec {
    pub state: Option<String>,
    pub assignee: Option<String>,
    pub author: Option<String>,
    pub repo: Option<String>,
    pub label: Option<String>,
    pub search: Option<String>,
    pub date: Option<DateFilter>,
    pub board: Option<String>,
    pub status: Option<String>,
    pub milestone: Option<String>,
    pub issue_type: Option<String>,
    pub unassigned: Option<bool>,
    pub has_linked_pr: Option<bool>,
    pub has_sub_issues: Option<bool>,
    pub sort: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_presets_and_explicit_date_ranges() {
        let now = Utc.with_ymd_and_hms(2026, 12, 22, 15, 0, 0).unwrap(); // Tuesday
        let today_morning = Utc.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap();
        let monday = Utc.with_ymd_and_hms(2026, 12, 21, 10, 0, 0).unwrap();
        let ten_days_ago = Utc.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap();
        let nov_mid = Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap();

        let f_today = DateFilter::from_preset(DateField::Created, DatePreset::Today);
        assert!(f_today.matches(Some(today_morning), now));
        assert!(!f_today.matches(Some(monday), now));

        let f_week = DateFilter::from_preset(DateField::Merged, DatePreset::ThisWeek);
        assert!(f_week.matches(Some(monday), now));
        assert!(f_week.matches(Some(today_morning), now));
        assert!(!f_week.matches(Some(ten_days_ago), now));
        assert_eq!(f_week.label(), "Merged: This week");

        let f_stale = DateFilter::from_preset(DateField::Updated, DatePreset::OlderThan7d);
        assert!(f_stale.matches(Some(ten_days_ago), now));
        assert!(!f_stale.matches(Some(monday), now));

        let f_nov = DateFilter::from_parts(Some("created"), None, Some("2026-11-01"), Some("2026-11-30")).unwrap();
        assert!(f_nov.matches(Some(nov_mid), now));
        assert!(!f_nov.matches(Some(ten_days_ago), now));
        assert_eq!(f_nov.label(), "Opened: 2026-11-01 – 2026-11-30");

        let f_last_month = DateFilter::from_preset(DateField::Closed, DatePreset::LastMonth);
        assert!(f_last_month.matches(Some(nov_mid), now));
        assert!(!f_last_month.matches(Some(ten_days_ago), now));
    }
}
