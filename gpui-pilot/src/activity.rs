//! Activity, after Gannin's `WorkLogPage`: who did what, day by day (or
//! week by week), for the org's members.
//!
//! - Work log: a grid of people and days, a dot per event (a commit, a
//!   review, a PR opened or merged, an issue opened or commented on),
//!   packed in a spiral as Gannin packs them, commits sized by lines.
//! - Threads: a lane per person, each PR they opened as a bar from its
//!   first commit to merge (or now while open), with its commits on it.
//! - Punchcards: weekday by hour for each person in their own time zone,
//!   shading working hours and highlighting out-of-hours activity, days off
//!   worked, usual span, and recorded time off.
//!
//! Events come from the pilot's copies of Gannin's caches, which its sync
//! keeps current: each PR's work log, and the
//! issues in `WorkLog/<org>.json`; people are the org's members from its
//! snapshot, less excluded authors and bots.

use crate::avatars::avatar;
use crate::charts::Theme;
use crate::issues::Tooltip;
use chrono::{DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, TimeZone, Timelike, Utc, Weekday};
use gpui::{div, prelude::*, px, ClickEvent, Context, EventEmitter, FontWeight, Hsla, SharedString, Window};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum EventKind {
    Commit,
    Review,
    PrOpened,
    PrMerged,
    IssueOpened,
    IssueComment,
}

impl EventKind {
    const ALL: [EventKind; 6] = [EventKind::Commit, EventKind::Review, EventKind::PrOpened, EventKind::PrMerged, EventKind::IssueOpened, EventKind::IssueComment];

    fn title(self) -> &'static str {
        match self {
            EventKind::Commit => "Commit",
            EventKind::Review => "Review",
            EventKind::PrOpened => "PR opened",
            EventKind::PrMerged => "PR merged",
            EventKind::IssueOpened => "Issue opened",
            EventKind::IssueComment => "Issue comment",
        }
    }

    /// The palette slot Gannin gives each kind.
    fn color(self, theme: &Theme) -> Hsla {
        theme.slot(match self {
            EventKind::Commit => 0,
            EventKind::Review => 1,
            EventKind::PrOpened => 2,
            EventKind::PrMerged => 3,
            EventKind::IssueOpened => 4,
            EventKind::IssueComment => 5,
        })
    }
}

#[derive(Clone)]
struct Event {
    kind: EventKind,
    login: String,
    at: DateTime<Utc>,
    /// Author's UTC offset in seconds (from a commit's timestamp), if known.
    utc_offset: Option<i32>,
    repo: String,
    number: i64,
    title: String,
    url: String,
    /// The issue's node ID, to open it in a drawer.
    issue_id: Option<String>,
    lines: i64,
}

impl Event {
    fn radius(&self) -> f32 {
        match self.kind {
            EventKind::Commit => (3. + 1.6 * (1. + self.lines as f32).log10()).min(9.),
            EventKind::Review => 5.,
            EventKind::IssueComment => 4.,
            _ => 6.5,
        }
    }
}

/// A PR someone opened, for Threads.
#[derive(Clone)]
struct Thread {
    login: String,
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    merged: bool,
    closed: bool,
    commits: Vec<(DateTime<Utc>, i64)>,
    reviews: usize,
    repo: String,
    number: i64,
    title: String,
    url: String,
}

#[derive(Clone, Debug)]
struct Person {
    login: String,
    name: String,
    avatar: Option<String>,
}

/// Working days and hours, matching Swift `WorkWeek` (Apple Calendar weekday
/// numbers: 1 = Sunday .. 7 = Saturday; Monday-first display order).
#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkWeek {
    days: BTreeSet<u32>,
    start_hour: u32,
    end_hour: u32,
    day_hours: HashMap<u32, (u32, u32)>,
}

impl Default for WorkWeek {
    fn default() -> Self {
        Self {
            days: [2, 3, 4, 5, 6].into_iter().collect(),
            start_hour: 9,
            end_hour: 17,
            day_hours: HashMap::new(),
        }
    }
}

/// Monday-first Apple Calendar weekday numbers (`[2, 3, 4, 5, 6, 7, 1]`).
const WEEKDAYS: [u32; 7] = [2, 3, 4, 5, 6, 7, 1];
const WEEKDAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn mon0_from_chrono(wd: Weekday) -> usize {
    wd.num_days_from_monday() as usize
}

impl WorkWeek {
    fn from_json(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let mut week = Self::default();
        if let Some(days) = obj.get("days").and_then(Value::as_array) {
            week.days = days.iter().filter_map(|d| d.as_u64().map(|n| n as u32)).filter(|d| (1..=7).contains(d)).collect();
        }
        if let Some(start) = obj.get("startHour").and_then(Value::as_u64) {
            week.start_hour = (start as u32).min(23);
        }
        if let Some(end) = obj.get("endHour").and_then(Value::as_u64) {
            week.end_hour = (end as u32).clamp(week.start_hour + 1, 24);
        }
        if let Some(map) = obj.get("dayHours").and_then(Value::as_object) {
            for (k, h) in map {
                if let (Ok(day), Some(start), Some(end)) = (k.parse::<u32>(), h["start"].as_u64(), h["end"].as_u64()) {
                    week.day_hours.insert(day, (start as u32, end as u32));
                }
            }
        }
        Some(week)
    }

    fn hours_for_mon0(&self, day_mon0: usize) -> (u32, u32) {
        let apple = WEEKDAYS[day_mon0 % 7];
        self.day_hours.get(&apple).copied().unwrap_or((self.start_hour, self.end_hour))
    }

    fn is_working_day_mon0(&self, day_mon0: usize) -> bool {
        self.days.contains(&WEEKDAYS[day_mon0 % 7])
    }

    fn is_working_time_mon0(&self, day_mon0: usize, hour: u32) -> bool {
        if !self.is_working_day_mon0(day_mon0) {
            return false;
        }
        let (start, end) = self.hours_for_mon0(day_mon0);
        hour >= start && hour < end
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum AbsenceKind {
    Holiday,
    Sick,
}

impl AbsenceKind {
    const ALL: [AbsenceKind; 2] = [AbsenceKind::Holiday, AbsenceKind::Sick];

    fn label(self) -> &'static str {
        match self {
            AbsenceKind::Holiday => "holiday",
            AbsenceKind::Sick => "sick",
        }
    }

    fn color(self, theme: &Theme) -> Hsla {
        match self {
            AbsenceKind::Holiday => theme.slot(4),
            AbsenceKind::Sick => theme.critical(),
        }
    }
}

#[derive(Clone, Debug)]
struct Absence {
    kind: AbsenceKind,
    start: NaiveDate,
    end: NaiveDate,
    half: bool,
}

impl Absence {
    fn covers(&self, day: NaiveDate) -> bool {
        day >= self.start && day <= self.end
    }
}

#[derive(Clone, Default, Debug)]
struct PersonWork {
    work_week: Option<WorkWeek>,
    time_zone: Option<String>,
    time_zone_offset: Option<i32>,
    absences: Vec<Absence>,
}

impl PersonWork {
    fn from_json(v: &Value) -> Self {
        let work_week = v.get("workWeek").and_then(WorkWeek::from_json);
        let time_zone = v.get("timeZone").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let time_zone_offset = time_zone.as_deref().and_then(resolve_tz_offset);
        let absences = v
            .get("absences")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|a| {
                        let kind = match a["kind"].as_str()? {
                            "Holiday" => AbsenceKind::Holiday,
                            "Sick" => AbsenceKind::Sick,
                            _ => return None,
                        };
                        let start = parse_absence_date(&a["start"])?;
                        let end = parse_absence_date(&a["end"])?;
                        let half = start == end && a.get("half").and_then(Value::as_str).is_some();
                        Some(Absence { kind, start, end, half })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { work_week, time_zone, time_zone_offset, absences }
    }

    fn days_off(&self, from: NaiveDate, to_exclusive: NaiveDate, week: &WorkWeek) -> BTreeMap<AbsenceKind, f64> {
        let mut counts = BTreeMap::new();
        let mut day = from;
        while day < to_exclusive {
            if week.is_working_day_mon0(mon0_from_chrono(day.weekday())) {
                if let Some(absence) = self.absences.iter().find(|a| a.covers(day)) {
                    *counts.entry(absence.kind).or_insert(0.0) += if absence.half { 0.5 } else { 1.0 };
                }
            }
            day += Duration::days(1);
        }
        counts
    }

    fn is_absent(&self, day: NaiveDate) -> bool {
        self.absences.iter().any(|a| a.covers(day))
    }
}

/// Parses an ISO-8601 date/timestamp or Apple reference-date float into a local `NaiveDate`.
fn parse_absence_date(v: &Value) -> Option<NaiveDate> {
    if let Some(s) = v.as_str() {
        if let Ok(dt) = s.parse::<DateTime<Utc>>() {
            return Some(dt.with_timezone(&Local).date_naive());
        }
        if let Ok(d) = NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d") {
            return Some(d);
        }
    }
    if let Some(secs) = v.as_f64() {
        // Apple's Foundation `Date` default JSON encoding: seconds since 2001-01-01T00:00:00Z.
        let unix = (secs + 978_307_200.0).round() as i64;
        if let Some(dt) = DateTime::from_timestamp(unix, 0) {
            return Some(dt.with_timezone(&Local).date_naive());
        }
    }
    None
}

/// Resolves an IANA time zone identifier (e.g. `"Europe/London"`) to its current
/// UTC offset in seconds using the OS `date` command. Runs off the main thread.
fn resolve_tz_offset(tz: &str) -> Option<i32> {
    let out = std::process::Command::new("date").env("TZ", tz).arg("+%z").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_hhmm_offset(raw.trim())
}

fn parse_hhmm_offset(raw: &str) -> Option<i32> {
    if raw.len() != 5 {
        return None;
    }
    let sign = match &raw[0..1] {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let hours: i32 = raw[1..3].parse().ok()?;
    let mins: i32 = raw[3..5].parse().ok()?;
    Some(sign * (hours * 3600 + mins * 60))
}

#[derive(Clone, Default)]
pub struct Data {
    people: Vec<Person>,
    events: Vec<Event>,
    threads: Vec<Thread>,
    work_week: WorkWeek,
    person_work: HashMap<String, PersonWork>,
}

fn date(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()?.parse().ok()
}

/// Extracts an explicit non-Z offset in seconds from an RFC-3339 timestamp string
/// (e.g. `2026-12-01T14:20:00+01:00` → `Some(3600)`), returning `None` for `Z`.
fn timestamp_offset(v: &Value) -> Option<i32> {
    let s = v.as_str()?;
    if s.ends_with('Z') || s.ends_with('z') {
        return None;
    }
    DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.offset().local_minus_utc())
}

fn read(path: std::path::PathBuf) -> Value {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Reads Gannin's caches for the org. Large: call off the main thread.
pub fn load(org: &str) -> Data {
    let config = crate::projects::effective_config(org);
    let listed = |key: &str, login: &str| config[key].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(login)));
    let excluded = |login: &str| {
        let lower = login.to_lowercase();
        listed("excludedAuthors", login) || ((lower.ends_with("-bot") || lower.ends_with("[bot]")) && !listed("includedAuthors", login))
    };
    let snapshot = read(crate::cache::path(crate::cache::Kind::Snapshots, org));
    let mut people: Vec<Person> = snapshot["members"]
        .as_array()
        .map(|m| {
            m.iter()
                .filter_map(|p| {
                    let login = p["login"].as_str()?.to_string();
                    let name = p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&login).to_string();
                    Some(Person { name, avatar: p["avatarUrl"].as_str().map(str::to_string), login })
                })
                .filter(|p| !excluded(&p.login))
                .collect()
        })
        .unwrap_or_default();
    people.sort_by_key(|p| p.name.to_lowercase());

    let excluded_repos: Vec<String> = config["excludedRepos"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let mut events = Vec::new();
    let mut threads = Vec::new();
    let store = read(crate::cache::path(crate::cache::Kind::PullRequests, org));
    for pr in store["pullRequests"].as_object().into_iter().flat_map(|m| m.values()) {
        let log = &pr["workLog"];
        if log.is_null() {
            continue;
        }
        let core = &pr["core"];
        let repo = core["repo"].as_str().unwrap_or("").to_string();
        if excluded_repos.contains(&repo) {
            continue;
        }
        let author = core["author"]["login"].as_str().unwrap_or("").to_string();
        let (number, title, url) = (core["number"].as_i64().unwrap_or(0), core["title"].as_str().unwrap_or("").to_string(), core["url"].as_str().unwrap_or("").to_string());
        let event = |kind, login: String, at, utc_offset, lines| Event { kind, login, at, utc_offset, repo: repo.clone(), number, title: title.clone(), url: url.clone(), issue_id: None, lines };
        let mut commits = Vec::new();
        for commit in log["commits"].as_array().into_iter().flatten() {
            let Some(at) = date(&commit["authoredAt"]) else { continue };
            let utc_offset = commit["utcOffset"].as_i64().map(|s| s as i32).or_else(|| timestamp_offset(&commit["authoredAt"]));
            let lines = commit["additions"].as_i64().unwrap_or(0) + commit["deletions"].as_i64().unwrap_or(0);
            commits.push((at, lines));
            let login = commit["author"].as_str().map(str::to_string).unwrap_or_else(|| author.clone());
            if !login.is_empty() {
                events.push(event(EventKind::Commit, login, at, utc_offset, lines));
            }
        }
        let mut reviews = 0;
        for review in log["reviews"].as_array().into_iter().flatten() {
            let (Some(login), Some(at)) = (review["author"].as_str(), date(&review["submittedAt"])) else { continue };
            if login != author {
                reviews += 1;
                events.push(event(EventKind::Review, login.to_string(), at, None, 0));
            }
        }
        let created = date(&core["createdAt"]);
        if let (Some(at), false) = (created, author.is_empty()) {
            events.push(event(EventKind::PrOpened, author.clone(), at, None, 0));
        }
        let merged = date(&core["mergedAt"]);
        if let Some(at) = merged {
            let by = log["mergedBy"].as_str().map(str::to_string).unwrap_or_else(|| author.clone());
            events.push(event(EventKind::PrMerged, by, at, None, 0));
        }
        if let Some(created) = created {
            let start = commits.iter().map(|c| c.0).min().map_or(created, |first| first.min(created));
            let closed = date(&log["closedAt"]);
            threads.push(Thread {
                login: author.clone(),
                start,
                end: merged.or(closed),
                merged: merged.is_some(),
                closed: merged.is_none() && closed.is_some(),
                commits,
                reviews,
                repo: repo.clone(),
                number,
                title: title.clone(),
                url: url.clone(),
            });
        }
    }
    let worklog = read(crate::cache::path(crate::cache::Kind::WorkLog, org));
    for issue in worklog["issues"].as_object().into_iter().flat_map(|m| m.values()) {
        let repo = issue["repo"].as_str().unwrap_or("").to_string();
        if excluded_repos.contains(&repo) {
            continue;
        }
        let base = |kind, login: &str, at| Event {
            kind,
            login: login.to_string(),
            at,
            utc_offset: None,
            repo: repo.clone(),
            number: issue["number"].as_i64().unwrap_or(0),
            title: issue["title"].as_str().unwrap_or("").to_string(),
            url: issue["url"].as_str().unwrap_or("").to_string(),
            issue_id: issue["id"].as_str().map(str::to_string),
            lines: 0,
        };
        if let (Some(author), Some(at)) = (issue["author"].as_str(), date(&issue["createdAt"])) {
            events.push(base(EventKind::IssueOpened, author, at));
        }
        for comment in issue["comments"].as_array().into_iter().flatten() {
            if let (Some(author), Some(at)) = (comment["author"].as_str(), date(&comment["createdAt"])) {
                events.push(base(EventKind::IssueComment, author, at));
            }
        }
    }
    let work_week = WorkWeek::from_json(&config["workWeek"]).unwrap_or_default();
    let mut person_work = HashMap::new();
    if let Some(home) = crate::harness_git::snapshots(org).into_iter().next() {
        for (path, text) in home.under(".gannin/people/") {
            let Some(login) = path.strip_prefix(".gannin/people/").and_then(|p| p.strip_suffix(".json")) else { continue };
            if let Ok(value) = serde_json::from_str::<Value>(text) {
                person_work.insert(login.to_string(), PersonWork::from_json(&value));
            }
        }
    }
    Data { people, events, threads, work_week, person_work }
}

// MARK: - Punchcards

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct Slot {
    /// Monday = 0 .. Sunday = 6.
    day: usize,
    hour: u32,
}

#[derive(Clone, Debug)]
struct Punchcard {
    person: Person,
    week: WorkWeek,
    /// Usual UTC offset in seconds from all stored commits, when known.
    utc_offset: Option<i32>,
    /// Explicit IANA time zone from `.gannin/people/<login>.json`, if set.
    time_zone: Option<String>,
    counts: HashMap<Slot, BTreeMap<EventKind, usize>>,
    total: usize,
    out_of_hours: usize,
    days_off_worked: usize,
    /// Median first and last activity of active working days, in minutes after midnight.
    usual_span: Option<(u32, u32)>,
    /// Working days off in the selected range, by absence kind.
    time_off: BTreeMap<AbsenceKind, f64>,
    /// Days in the selected range with activity while recorded absent.
    active_while_off: usize,
}

impl Punchcard {
    fn cards(data: &Data, from: DateTime<Utc>, to: DateTime<Utc>, from_day: NaiveDate, to_day_exclusive: NaiveDate) -> Vec<Self> {
        let is_punchcard_event = |e: &&Event| matches!(e.kind, EventKind::Commit | EventKind::Review | EventKind::PrOpened);
        // Everyone's usual offset comes from all their stored commits, not just
        // this page's, so a quiet fortnight still has one.
        let mut offsets: HashMap<&str, HashMap<i32, usize>> = HashMap::new();
        for event in data.events.iter().filter(is_punchcard_event) {
            if let Some(offset) = event.utc_offset {
                *offsets.entry(event.login.as_str()).or_default().entry(offset).or_default() += 1;
            }
        }
        let mut in_range: HashMap<&str, Vec<&Event>> = HashMap::new();
        for event in data.events.iter().filter(is_punchcard_event).filter(|e| e.at >= from && e.at < to) {
            in_range.entry(event.login.as_str()).or_default().push(event);
        }
        let viewer_offset = Local::now().offset().local_minus_utc();
        data.people
            .iter()
            .map(|person| {
                let usual = offsets
                    .get(person.login.as_str())
                    .and_then(|map| map.iter().max_by_key(|(_, c)| *c).map(|(off, _)| *off));
                let pw = data.person_work.get(&person.login);
                let week = pw.and_then(|p| p.work_week.clone()).unwrap_or_else(|| data.work_week.clone());
                let events = in_range.get(person.login.as_str()).map(Vec::as_slice).unwrap_or(&[]);
                Self::build(person.clone(), events, usual, pw, week, from_day, to_day_exclusive, viewer_offset)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        person: Person,
        events: &[&Event],
        usual_offset: Option<i32>,
        person_work: Option<&PersonWork>,
        week: WorkWeek,
        from_day: NaiveDate,
        to_day_exclusive: NaiveDate,
        viewer_offset: i32,
    ) -> Self {
        let time_zone = person_work.and_then(|p| p.time_zone.clone());
        let fixed_tz_offset = person_work.and_then(|p| p.time_zone_offset);
        let mut counts: HashMap<Slot, BTreeMap<EventKind, usize>> = HashMap::new();
        let mut out_of_hours = 0usize;
        // Per local date: (day_mon0, min_minute, max_minute).
        let mut days: HashMap<NaiveDate, (usize, u32, u32)> = HashMap::new();
        let mut active_viewer_days: BTreeSet<NaiveDate> = BTreeSet::new();

        for event in events {
            let offset_secs = fixed_tz_offset.or(event.utc_offset).or(usual_offset).unwrap_or(viewer_offset);
            let offset = FixedOffset::east_opt(offset_secs).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
            let local_dt = event.at.with_timezone(&offset);
            let day = mon0_from_chrono(local_dt.weekday());
            let hour = local_dt.hour();
            let minute = hour * 60 + local_dt.minute();
            *counts.entry(Slot { day, hour }).or_default().entry(event.kind).or_default() += 1;
            if !week.is_working_time_mon0(day, hour) {
                out_of_hours += 1;
            }
            let date_key = local_dt.date_naive();
            days.entry(date_key)
                .and_modify(|(_, min_m, max_m)| {
                    *min_m = (*min_m).min(minute);
                    *max_m = (*max_m).max(minute);
                })
                .or_insert((day, minute, minute));
            active_viewer_days.insert(event.at.with_timezone(&Local).date_naive());
        }

        let days_off_worked = days.values().filter(|(day, _, _)| !week.is_working_day_mon0(*day)).count();
        let working_days: Vec<(u32, u32)> = days.values().filter(|(day, _, _)| week.is_working_day_mon0(*day)).map(|(_, min_m, max_m)| (*min_m, *max_m)).collect();
        let usual_span = if working_days.len() >= 3 {
            let mut starts: Vec<u32> = working_days.iter().map(|(s, _)| *s).collect();
            let mut ends: Vec<u32> = working_days.iter().map(|(_, e)| *e).collect();
            starts.sort_unstable();
            ends.sort_unstable();
            Some((starts[starts.len() / 2], ends[ends.len() / 2]))
        } else {
            None
        };
        let time_off = person_work.map(|p| p.days_off(from_day, to_day_exclusive, &week)).unwrap_or_default();
        let active_while_off = person_work.map(|p| active_viewer_days.iter().filter(|d| p.is_absent(**d)).count()).unwrap_or(0);

        Self {
            person,
            week,
            utc_offset: usual_offset,
            time_zone,
            counts,
            total: events.len(),
            out_of_hours,
            days_off_worked,
            usual_span,
            time_off,
            active_while_off,
        }
    }

    fn slot_count(&self, slot: Slot) -> usize {
        self.counts.get(&slot).map(|m| m.values().sum()).unwrap_or(0)
    }

    fn busiest(&self) -> usize {
        self.counts.values().map(|m| m.values().sum()).max().unwrap_or(0)
    }

    fn zone_label(&self) -> String {
        if let Some(tz) = &self.time_zone {
            return tz.rsplit('/').next().unwrap_or(tz).replace('_', " ");
        }
        let Some(offset) = self.utc_offset else { return "Your time zone".into() };
        if offset == 0 {
            return "UTC".into();
        }
        let mins = offset.abs() / 60;
        let sign = if offset < 0 { "-" } else { "+" };
        if mins % 60 == 0 {
            format!("UTC{sign}{}", mins / 60)
        } else {
            format!("UTC{sign}{}:{:02}", mins / 60, mins % 60)
        }
    }

    fn zone_tooltip(&self) -> &'static str {
        if self.time_zone.is_some() {
            "Set in their Time off"
        } else if self.utc_offset.is_some() {
            "Their most common offset across their commits"
        } else {
            "No commits to tell their time zone from, so this is shown in yours"
        }
    }

    /// Rows drawn: the full Mon–Sun week, or the single day plus any spillover
    /// weekday in the person's own time zone.
    fn rows(&self, single_day: Option<usize>) -> Vec<usize> {
        let Some(day) = single_day else { return (0..7).collect() };
        let mut set: BTreeSet<usize> = self.counts.keys().map(|s| s.day).collect();
        set.insert(day);
        set.into_iter().collect()
    }

    fn caption(&self) -> String {
        if self.total == 0 {
            return "No activity in this range".into();
        }
        let mut parts = vec![if self.total == 1 { "1 event".into() } else { format!("{} events", self.total) }];
        let share = ((self.out_of_hours as f64 / self.total as f64) * 100.0).round() as usize;
        parts.push(format!("{share}% outside hours"));
        if self.days_off_worked > 0 {
            parts.push(if self.days_off_worked == 1 {
                "1 day off worked".into()
            } else {
                format!("{} days off worked", self.days_off_worked)
            });
        }
        if let Some((start, end)) = self.usual_span {
            parts.push(format!("usually {:02}:{:02} - {:02}:{:02}", start / 60, start % 60, end / 60, end % 60));
        }
        parts.join(" · ")
    }

    fn slot_tooltip(&self, slot: Slot) -> String {
        let hours = format!("{} {:02}:00 - {:02}:00", WEEKDAY_NAMES[slot.day % 7], slot.hour, slot.hour + 1);
        let Some(kinds) = self.counts.get(&slot).filter(|m| !m.is_empty()) else {
            return format!("{hours} · nothing");
        };
        let parts: Vec<String> = [EventKind::Commit, EventKind::Review, EventKind::PrOpened]
            .into_iter()
            .filter_map(|k| {
                let n = *kinds.get(&k)?;
                if n == 0 {
                    return None;
                }
                Some(match k {
                    EventKind::Commit => if n == 1 { "1 commit".into() } else { format!("{n} commits") },
                    EventKind::Review => if n == 1 { "1 review".into() } else { format!("{n} reviews") },
                    EventKind::PrOpened => if n == 1 { "1 PR opened".into() } else { format!("{n} PRs opened") },
                    _ => return None,
                })
            })
            .collect();
        format!("{hours} · {}", parts.join(", "))
    }
}

fn format_days(days: f64) -> String {
    if (days - 1.0).abs() < f64::EPSILON {
        "1 day".into()
    } else if (days.fract()).abs() < 0.05 {
        format!("{} days", days.round() as i64)
    } else {
        format!("{days:.1} days")
    }
}

/// Counts by kind over the last 14 days, for checking from a shell.
pub fn print_summary(org: &str) {
    let data = load(org);
    let since = Utc::now() - Duration::days(14);
    let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
    for event in data.events.iter().filter(|e| e.at >= since) {
        *counts.entry(event.kind.title()).or_default() += 1;
    }
    println!("{} people, {} threads; last 14 days: {counts:?}", data.people.len(), data.threads.len());
}

// MARK: - The page

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    WorkLog,
    Threads,
    Punchcards,
}

#[derive(Clone, Copy, PartialEq)]
enum Scale {
    /// One day a page: Punchcards only.
    Day,
    Days,
    Weeks,
}

/// A dot or bar clicked: the workspace opens an issue in a drawer, else the
/// PR or issue on GitHub.
pub struct OpenItem {
    pub issue_id: Option<String>,
    pub url: String,
}

impl EventEmitter<OpenItem> for ActivityPage {}

pub struct ActivityPage {
    org: Option<String>,
    data: Option<Data>,
    tab: Tab,
    scale: Scale,
    /// Pages back from now.
    page: i64,
    hidden: BTreeSet<EventKind>,
    repo: Option<String>,
    filter_open: bool,
    /// The page's width, measured as it's laid out, so the columns share it.
    width: std::rc::Rc<std::cell::Cell<f32>>,
    generation: u64,
}

const NAME_WIDTH: f32 = 170.;
/// The narrowest a column gets, and its width before the page is measured.
const COLUMN_WIDTH: f32 = 76.;
const ROW_HEIGHT: f32 = 104.;

fn local_midnight(date: NaiveDate) -> DateTime<Utc> {
    Local.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map(|t| t.with_timezone(&Utc)).unwrap_or_default()
}

impl ActivityPage {
    pub fn new(org: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut page = Self { org, data: None, tab: Tab::WorkLog, scale: Scale::Days, page: 0, hidden: BTreeSet::new(), repo: None, filter_open: false, width: Default::default(), generation: 0 };
        page.load(cx);
        page
    }

    pub fn set_org(&mut self, org: Option<String>, cx: &mut Context<Self>) {
        if org != self.org {
            self.org = org;
            self.repo = None;
            self.load(cx);
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let data = cx.background_executor().spawn(async move { load(&org) }).await;
            this.update(cx, |page, cx| {
                if page.generation == generation {
                    page.data = Some(data);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The chosen scale, or Days on tabs that don't offer a single Day.
    fn effective_scale(&self) -> Scale {
        if self.tab != Tab::Punchcards && self.scale == Scale::Day {
            Scale::Days
        } else {
            self.scale
        }
    }

    /// The columns shown, oldest first: 1 day, 14 days, or 12 weeks, paged back.
    fn columns(&self) -> Vec<(DateTime<Utc>, DateTime<Utc>, NaiveDate)> {
        let today = Local::now().date_naive();
        match self.effective_scale() {
            Scale::Day => {
                let day = today - Duration::days(self.page);
                vec![(local_midnight(day), local_midnight(day + Duration::days(1)), day)]
            }
            Scale::Days => (0..14)
                .rev()
                .map(|i| {
                    let day = today - Duration::days(i + self.page * 14);
                    (local_midnight(day), local_midnight(day + Duration::days(1)), day)
                })
                .collect(),
            Scale::Weeks => {
                let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
                (0..12)
                    .rev()
                    .map(|i| {
                        let week = monday - Duration::days(7 * (i + self.page * 12));
                        (local_midnight(week), local_midnight(week + Duration::days(7)), week)
                    })
                    .collect()
            }
        }
    }

    /// Each column's width: the page's width less the names, shared out.
    fn column_width(&self, columns: usize) -> f32 {
        let width = self.width.get();
        if width <= 0. || columns == 0 {
            return COLUMN_WIDTH;
        }
        ((width - NAME_WIDTH) / columns as f32).floor().max(40.)
    }

    fn shows(&self, event: &Event) -> bool {
        !self.hidden.contains(&event.kind) && self.repo.as_ref().is_none_or(|r| *r == event.repo)
    }

    fn chip(id: SharedString, label: String, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .px_2()
            .py_0p5()
            .rounded_md()
            .text_xs()
            .cursor_pointer()
            .text_color(if on { theme.fg } else { theme.secondary })
            .when(on, |d| d.bg(theme.row_selected))
            .hover(|s| s.bg(theme.row_selected))
            .child(label)
    }

    fn toolbar(&self, data: &Data, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.effective_scale();
        let columns = self.columns();
        let (first, last) = (columns[0].2, columns[columns.len() - 1].2);
        let last_day = if scale == Scale::Weeks { last + Duration::days(6) } else { last };
        let range = if scale == Scale::Day {
            first.format("%a %-d %b").to_string()
        } else if first.month() == last_day.month() {
            format!("{} - {}", first.format("%-d"), last_day.format("%-d %b"))
        } else {
            format!("{} - {}", first.format("%-d %b"), last_day.format("%-d %b"))
        };
        let group = |children: Vec<gpui::AnyElement>| div().p_0p5().flex().flex_row().gap_0p5().rounded_md().bg(theme.tile).children(children);
        let tabs = vec![
            Self::chip("tab-work-log".into(), "Work log".into(), self.tab == Tab::WorkLog, theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.tab = Tab::WorkLog;
                    if page.scale == Scale::Day {
                        page.page = 0;
                    }
                    cx.notify();
                }))
                .into_any_element(),
            Self::chip("tab-threads".into(), "Threads".into(), self.tab == Tab::Threads, theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.tab = Tab::Threads;
                    if page.scale == Scale::Day {
                        page.page = 0;
                    }
                    cx.notify();
                }))
                .into_any_element(),
            Self::chip("tab-punchcards".into(), "Punchcards".into(), self.tab == Tab::Punchcards, theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.tab = Tab::Punchcards;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        let mut scales = Vec::new();
        if self.tab == Tab::Punchcards {
            scales.push(
                Self::chip("scale-day".into(), "Day".into(), scale == Scale::Day, theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.scale = Scale::Day;
                        page.page = 0;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        scales.push(
            Self::chip("scale-days".into(), "Days".into(), scale == Scale::Days, theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.scale = Scale::Days;
                    page.page = 0;
                    cx.notify();
                }))
                .into_any_element(),
        );
        scales.push(
            Self::chip("scale-weeks".into(), "Weeks".into(), scale == Scale::Weeks, theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.scale = Scale::Weeks;
                    page.page = 0;
                    cx.notify();
                }))
                .into_any_element(),
        );
        // Up to a year back, as Gannin pages.
        let can_go_back = (Utc::now() - columns[0].0).num_days() < 365;
        let paging = vec![
            Self::chip("earlier".into(), "‹ Earlier".into(), false, theme)
                .when(!can_go_back, |d| d.opacity(0.4))
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    if can_go_back {
                        page.page += 1;
                        cx.notify();
                    }
                }))
                .into_any_element(),
            Self::chip("today".into(), "Today".into(), false, theme)
                .when(self.page == 0, |d| d.opacity(0.4))
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.page = 0;
                    cx.notify();
                }))
                .into_any_element(),
            Self::chip("later".into(), "Later ›".into(), false, theme)
                .when(self.page == 0, |d| d.opacity(0.4))
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.page = (page.page - 1).max(0);
                    cx.notify();
                }))
                .into_any_element(),
        ];
        let filtered = !self.hidden.is_empty() || self.repo.is_some();
        let mut repos: Vec<String> = data.events.iter().map(|e| e.repo.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        repos.sort_by_key(|r| r.to_lowercase());
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(group(tabs))
                    .child(div().text_color(theme.secondary).child(range))
                    .child(group(scales))
                    .child(div().flex_1())
                    .when(self.tab == Tab::WorkLog, |d| {
                        d.child(
                            Self::chip("filter".into(), if filtered { "Filter ●".into() } else { "Filter".into() }, self.filter_open, theme)
                                .border_1()
                                .border_color(if filtered { theme.selected } else { theme.border })
                                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    page.filter_open = !page.filter_open;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(group(paging)),
            )
            .when(self.filter_open && self.tab == Tab::WorkLog, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(div().text_xs().text_color(theme.secondary).child("Show"))
                        .child(div().flex().flex_row().flex_wrap().gap_1().children(EventKind::ALL.into_iter().map(|kind| {
                            let on = !self.hidden.contains(&kind);
                            Self::chip(SharedString::from(format!("kind-{}", kind.title())), format!("{} {}", if on { "✓" } else { " " }, kind.title()), on, theme)
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                    if !page.hidden.remove(&kind) {
                                        page.hidden.insert(kind);
                                    }
                                    cx.notify();
                                }))
                        })))
                        .child(div().text_xs().text_color(theme.secondary).child("Repository"))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_1()
                                .child(Self::chip("repo-all".into(), "All Repositories".into(), self.repo.is_none(), theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    page.repo = None;
                                    cx.notify();
                                })))
                                .children(repos.into_iter().enumerate().map(|(i, repo)| {
                                    let on = self.repo.as_deref() == Some(repo.as_str());
                                    let short = repo.rsplit('/').next().unwrap_or(&repo).to_string();
                                    Self::chip(SharedString::from(format!("repo-{i}")), short, on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                        page.repo = Some(repo.clone());
                                        cx.notify();
                                    }))
                                })),
                        ),
                )
            })
    }

    fn work_log(&self, data: &Data, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = self.columns();
        let column_width = self.column_width(columns.len());
        let (from, to) = (columns[0].0, columns[columns.len() - 1].1);
        // Events by person and column.
        let mut cells: HashMap<(&str, usize), Vec<&Event>> = HashMap::new();
        for event in data.events.iter().filter(|e| e.at >= from && e.at < to && self.shows(e)) {
            if let Some(column) = columns.iter().position(|(start, end, _)| event.at >= *start && event.at < *end) {
                cells.entry((event.login.as_str(), column)).or_default().push(event);
            }
        }
        let header = div()
            .flex_none()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(NAME_WIDTH)).flex_none())
            .children(columns.iter().map(|(_, _, day)| {
                let (big, small) = match self.effective_scale() {
                    Scale::Day | Scale::Days => (day.format("%-d").to_string(), day.format("%a").to_string().to_uppercase()),
                    Scale::Weeks => (day.format("%-d").to_string(), day.format("%b").to_string().to_uppercase()),
                };
                div()
                    .w(px(column_width))
                    .flex_none()
                    .py_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().text_lg().child(big))
                    .child(div().text_xs().text_color(theme.secondary).child(small))
            }));
        let rows = data.people.iter().enumerate().map(|(row, person)| {
            div()
                .flex_none()
                .h(px(ROW_HEIGHT))
                .flex()
                .flex_row()
                .border_b_1()
                .border_color(theme.grid)
                .child(
                    div()
                        .w(px(NAME_WIDTH))
                        .flex_none()
                        .px_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(avatar(&person.login, person.avatar.as_deref(), 22., theme, cx))
                        .child(div().truncate().child(person.name.clone())),
                )
                .children((0..columns.len()).map(|column| {
                    let mut events = cells.get(&(person.login.as_str(), column)).cloned().unwrap_or_default();
                    // Biggest first, spiralling out (golden angle).
                    events.sort_by(|a, b| b.radius().partial_cmp(&a.radius()).unwrap_or(std::cmp::Ordering::Equal));
                    let mut placed: Vec<(f32, f32, f32, &Event)> = Vec::new();
                    for (i, event) in events.iter().enumerate() {
                        let angle = i as f32 * 2.399_963;
                        let distance = 1.6 * (i as f32).sqrt() * 6.;
                        placed.push((distance * angle.cos(), distance * angle.sin(), event.radius(), event));
                    }
                    let extent = placed.iter().map(|(x, y, r, _)| (x * x + y * y).sqrt() + r).fold(0f32, f32::max);
                    let room = (column_width.min(ROW_HEIGHT) / 2.) - 6.;
                    let scale = if extent > room { room / extent } else { 1. };
                    div()
                        .w(px(column_width))
                        .h_full()
                        .flex_none()
                        .relative()
                        .children(placed.into_iter().enumerate().map(|(i, (x, y, r, event))| {
                            let size = (r * 2. * scale).max(3.);
                            let left = column_width / 2. + x * scale - size / 2.;
                            let top = ROW_HEIGHT / 2. + y * scale - size / 2.;
                            let tip = format!(
                                "{} · {}#{} {}{} · {}",
                                event.kind.title(),
                                event.repo.rsplit('/').next().unwrap_or(&event.repo),
                                event.number,
                                event.title,
                                if event.kind == EventKind::Commit { format!(" · {} lines", event.lines) } else { String::new() },
                                event.at.with_timezone(&Local).format("%a %-d %b, %H:%M")
                            );
                            let open = OpenItem { issue_id: event.issue_id.clone(), url: event.url.clone() };
                            div()
                                .id(SharedString::from(format!("dot-{row}-{column}-{i}")))
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                .size(px(size))
                                .rounded_full()
                                .bg(event.kind.color(theme))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.7))
                                .tooltip(move |_, cx| cx.new(|_| Tooltip(tip.clone())).into())
                                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    cx.emit(OpenItem { issue_id: open.issue_id.clone(), url: open.url.clone() })
                                }))
                        }))
                }))
        });
        let legend = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_3()
            .pt_3()
            .children(EventKind::ALL.into_iter().filter(|k| !self.hidden.contains(k)).map(|kind| {
                div().flex().flex_row().items_center().gap_1().child(div().size(px(9.)).rounded_full().bg(kind.color(theme))).child(div().text_xs().child(kind.title()))
            }))
            .child(div().text_xs().text_color(theme.secondary).child("Commit dots grow with lines changed. Hover a dot for detail, click to open its PR or issue."));
        div().flex().flex_col().child(header).children(rows).child(legend)
    }

    fn threads(&self, data: &Data, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = self.columns();
        let (from, to) = (columns[0].0, columns[columns.len() - 1].1);
        let now = Utc::now();
        let width = self.column_width(columns.len()) * columns.len() as f32;
        let span = (to - from).num_seconds().max(1) as f32;
        let x = |t: DateTime<Utc>| ((t - from).num_seconds() as f32 / span * width).clamp(0., width);
        let lanes = data.people.iter().enumerate().map(|(lane, person)| {
            let mut bars: Vec<&Thread> = data.threads.iter().filter(|t| t.login == person.login && t.start < to && t.end.unwrap_or(now) >= from).collect();
            bars.sort_by_key(|t| t.start);
            // Rows, packed greedily by start.
            let mut rows: Vec<f32> = Vec::new();
            let mut placed = Vec::new();
            for bar in &bars {
                let (left, right) = (x(bar.start), x(bar.end.unwrap_or(now)).max(x(bar.start) + 4.));
                let row = rows.iter().position(|end| *end + width * 0.01 <= left).unwrap_or_else(|| {
                    rows.push(0.);
                    rows.len() - 1
                });
                rows[row] = right;
                placed.push((row, left, right, *bar));
            }
            let reviews = data.events.iter().filter(|e| e.login == person.login && e.kind == EventKind::Review && e.at >= from && e.at < to).count();
            let height = (rows.len().max(1) as f32) * 18. + 8.;
            div()
                .flex_none()
                .flex()
                .flex_row()
                .border_b_1()
                .border_color(theme.grid)
                .child(
                    div()
                        .w(px(NAME_WIDTH))
                        .flex_none()
                        .px_2()
                        .py_1()
                        .flex()
                        .flex_col()
                        .child(div().flex().flex_row().items_center().gap_2().child(avatar(&person.login, person.avatar.as_deref(), 22., theme, cx)).child(div().truncate().child(person.name.clone())))
                        .child(div().text_xs().text_color(theme.secondary).child(format!("{} PRs · {reviews} reviews", bars.len()))),
                )
                .child(div().w(px(width)).h(px(height)).flex_none().relative().children(placed.into_iter().enumerate().map(|(i, (row, left, right, bar))| {
                    let tint = if bar.closed { theme.neutral() } else { EventKind::PrOpened.color(theme) };
                    let tip = format!(
                        "{}#{} {}\nStarted {}{}\n{} commits · {} reviews",
                        bar.repo.rsplit('/').next().unwrap_or(&bar.repo),
                        bar.number,
                        bar.title,
                        bar.start.with_timezone(&Local).format("%-d %b"),
                        match (bar.merged, bar.end) {
                            (true, Some(end)) => format!(", merged {}", end.with_timezone(&Local).format("%-d %b")),
                            (false, Some(end)) => format!(", closed {}", end.with_timezone(&Local).format("%-d %b")),
                            _ => ", open".into(),
                        },
                        bar.commits.len(),
                        bar.reviews
                    );
                    let url = bar.url.clone();
                    div()
                        .id(SharedString::from(format!("bar-{lane}-{i}")))
                        .absolute()
                        .left(px(left))
                        .top(px(4. + row as f32 * 18.))
                        .w(px(right - left))
                        .h(px(12.))
                        .rounded_full()
                        .bg(tint.opacity(0.35))
                        .border_1()
                        .border_color(tint)
                        .cursor_pointer()
                        .tooltip(move |_, cx| cx.new(|_| Tooltip(tip.clone())).into())
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(OpenItem { issue_id: None, url: url.clone() })))
                        .children(bar.commits.iter().filter(|(at, _)| *at >= from && *at < to).map(|(at, _)| {
                            div().absolute().left(px(x(*at) - left - 2.)).top(px(3.)).size(px(4.)).rounded_full().bg(EventKind::Commit.color(theme))
                        }))
                })))
        });
        div()
            .flex()
            .flex_col()
            .children(lanes)
            .child(div().pt_3().text_xs().text_color(theme.secondary).child("Bars are PRs they opened, from first commit to merge, or to now while open. Dots on a bar are its commits."))
    }

    fn punchcards(&self, data: &Data, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.effective_scale();
        let columns = self.columns();
        let (from, to) = (columns[0].0, columns[columns.len() - 1].1);
        let from_day = columns[0].2;
        let to_day_exclusive = if scale == Scale::Weeks {
            columns[columns.len() - 1].2 + Duration::days(7)
        } else {
            columns[columns.len() - 1].2 + Duration::days(1)
        };
        let single_day = (scale == Scale::Day).then(|| mon0_from_chrono(from_day.weekday()));
        let cards = Punchcard::cards(data, from, to, from_day, to_day_exclusive);

        // Adaptive grid matching Swift's `GridItem(.adaptive(minimum: 380), spacing: 16)`.
        let gap = 16.0_f32;
        let available = self.width.get();
        let col_count = if available > 0.0 {
            (((available + gap) / (380.0 + gap)).floor() as usize).max(1)
        } else {
            2
        };
        let card_width = if available > 0.0 {
            ((available - gap * (col_count.saturating_sub(1) as f32)) / col_count as f32).floor().max(320.0)
        } else {
            420.0
        };
        let label_width = 32.0_f32;
        let row_height = if single_day.is_some() { 24.0_f32 } else { 16.0_f32 };
        let grid_inner_w = (card_width - 24.0 - label_width).max(240.0);
        let cell_w = (grid_inner_w / 24.0).floor().max(10.0);
        let max_radius = (cell_w.min(row_height) / 2.0 - 1.0).max(2.0);

        let card_elements: Vec<gpui::AnyElement> = cards
            .into_iter()
            .enumerate()
            .map(|(card_idx, card)| {
                let rows = card.rows(single_day);
                let busiest = card.busiest().max(1) as f64;
                let zone_label = card.zone_label();
                let zone_tip = card.zone_tooltip();
                let caption = card.caption();

                let grid_rows = rows.into_iter().map(|day| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .h(px(row_height))
                        .child(
                            div()
                                .w(px(label_width))
                                .flex_none()
                                .text_xs()
                                .text_color(theme.secondary)
                                .child(WEEKDAY_NAMES[day % 7]),
                        )
                        .children((0..24u32).map(|hour| {
                            let slot = Slot { day, hour };
                            let working = card.week.is_working_time_mon0(day, hour);
                            let count = card.slot_count(slot);
                            let tip = card.slot_tooltip(slot);
                            let dot = (count > 0).then(|| {
                                let radius = (max_radius * ((count as f64 / busiest).sqrt() as f32)).max(1.5);
                                let diameter = radius * 2.0;
                                div().size(px(diameter)).rounded_full().bg(theme.fg.opacity(0.75))
                            });
                            div()
                                .id(SharedString::from(format!("pc-{card_idx}-{day}-{hour}")))
                                .w(px(cell_w))
                                .h(px(row_height))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(working, |d| d.bg(theme.secondary.opacity(0.14)))
                                .hover(|s| s.border_1().border_color(theme.secondary).rounded(px(2.)))
                                .tooltip(move |_, cx| cx.new(|_| Tooltip(tip.clone())).into())
                                .children(dot)
                        }))
                });

                let axis = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pt(px(2.))
                    .child(div().w(px(label_width)).flex_none())
                    .children([0u32, 6, 12, 18].into_iter().map(|hour| {
                        div()
                            .w(px(cell_w * 6.0))
                            .flex_none()
                            .text_xs()
                            .text_color(theme.tertiary)
                            .child(format!("{hour:02}:00"))
                    }));

                let time_off_items: Vec<gpui::AnyElement> = AbsenceKind::ALL
                    .into_iter()
                    .filter_map(|kind| {
                        let days = *card.time_off.get(&kind)?;
                        if days <= 0.0 {
                            return None;
                        }
                        Some(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(div().size(px(7.)).rounded_full().bg(kind.color(theme)))
                                .child(div().text_xs().child(format!("{} {}", format_days(days), kind.label())))
                                .into_any_element(),
                        )
                    })
                    .collect();

                div()
                    .w(px(card_width))
                    .flex_none()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.tile)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(avatar(&card.person.login, card.person.avatar.as_deref(), 22., theme, cx))
                            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(card.person.name.clone()))
                            .child(
                                div()
                                    .id(SharedString::from(format!("pc-zone-{card_idx}")))
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme.secondary)
                                    .tooltip(move |_, cx| cx.new(|_| Tooltip(zone_tip.into())).into())
                                    .child(zone_label),
                            ),
                    )
                    .child(div().flex().flex_col().children(grid_rows).child(axis))
                    .child(div().text_xs().text_color(theme.secondary).truncate().child(caption))
                    .when(!time_off_items.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2p5()
                                .children(time_off_items)
                                .when(card.active_while_off > 0, |d| {
                                    let note = if card.active_while_off == 1 {
                                        "active on 1 of them".to_string()
                                    } else {
                                        format!("active on {} of them", card.active_while_off)
                                    };
                                    d.child(div().text_xs().text_color(theme.secondary).child(note))
                                }),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let mut grid_rows = Vec::new();
        let mut iter = card_elements.into_iter();
        loop {
            let chunk: Vec<gpui::AnyElement> = iter.by_ref().take(col_count).collect();
            if chunk.is_empty() {
                break;
            }
            grid_rows.push(div().flex().flex_row().items_start().gap_4().children(chunk));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .pt_1()
            .children(grid_rows)
            .child(div().text_xs().text_color(theme.tertiary).child(
                "Times are in each person's time zone: the one set in their Time off, else commits count at the time on the author's clock and everything else in their usual offset. Shaded hours are their working pattern, or the org's working week from Settings.",
            ))
    }
}

impl Render for ActivityPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let Some(data) = self.data.clone() else {
            return div().size_full().p_4().bg(theme.bg).text_color(theme.secondary).child("Loading recent activity").into_any_element();
        };
        let body = if data.people.is_empty() {
            div().p_4().text_color(theme.secondary).child("No members in Gannin's snapshot of this org yet.").into_any_element()
        } else {
            match self.tab {
                Tab::WorkLog => self.work_log(&data, &theme, cx).into_any_element(),
                Tab::Threads => self.threads(&data, &theme, cx).into_any_element(),
                Tab::Punchcards => self.punchcards(&data, &theme, cx).into_any_element(),
            }
        };
        div()
            .id("activity")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.bg)
            .font_weight(FontWeight::NORMAL)
            .child(self.toolbar(&data, &theme, cx))
            .child(div().flex_none().w_full().min_w_0().px_4().h(px(0.)).child({
                // Measures the width the grid has, so its columns share it.
                let width = self.width.clone();
                gpui::canvas(
                    move |bounds, window, _| {
                        let now = f32::from(bounds.size.width);
                        if (now - width.get()).abs() > 1. {
                            width.set(now);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .w_full()
                .h(px(0.))
            }))
            .child(div().id("activity-body").flex_1().min_h_0().w_full().min_w_0().overflow_scroll().px_4().pb_4().child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse::<DateTime<Utc>>().unwrap()
    }

    fn make_event(kind: EventKind, login: &str, at: &str, utc_offset: Option<i32>) -> Event {
        Event {
            kind,
            login: login.into(),
            at: utc(at),
            utc_offset,
            repo: "acme/api".into(),
            number: 1,
            title: "Test".into(),
            url: "https://github.com/acme/api/pull/1".into(),
            issue_id: None,
            lines: 10,
        }
    }

    #[test]
    fn work_week_parses_custom_days_and_day_hours() {
        let week = WorkWeek::from_json(&json!({
            "days": [2, 3, 4, 5],
            "startHour": 8,
            "endHour": 16,
            "dayHours": { "5": { "start": 9, "end": 13 } }
        }))
        .unwrap();
        // Monday (mon0 = 0, Apple weekday 2): 08..16
        assert!(week.is_working_time_mon0(0, 8));
        assert!(!week.is_working_time_mon0(0, 16));
        // Thursday (mon0 = 3, Apple weekday 5): override 09..13
        assert!(!week.is_working_time_mon0(3, 8));
        assert!(week.is_working_time_mon0(3, 9));
        assert!(!week.is_working_time_mon0(3, 13));
        // Friday (mon0 = 4, Apple weekday 6): not in days
        assert!(!week.is_working_day_mon0(4));
    }

    #[test]
    fn punchcard_counts_pr_events_skips_merges_and_computes_span_and_out_of_hours() {
        // 2026-12-07 is Monday; 2026-12-08 Tue; 2026-12-09 Wed; 2026-12-12 Sat.
        let data = Data {
            people: vec![Person { login: "alice".into(), name: "Alice".into(), avatar: None }],
            events: vec![
                // Mon 10:00 and 16:30 UTC (in working hours)
                make_event(EventKind::Commit, "alice", "2026-12-07T10:00:00Z", Some(0)),
                make_event(EventKind::Review, "alice", "2026-12-07T16:30:00Z", None),
                // Tue 09:30 and 17:30 UTC (17:30 is outside 09..17)
                make_event(EventKind::Commit, "alice", "2026-12-08T09:30:00Z", Some(0)),
                make_event(EventKind::PrOpened, "alice", "2026-12-08T17:30:00Z", None),
                // Wed 09:00 and 15:00 UTC
                make_event(EventKind::Commit, "alice", "2026-12-09T09:00:00Z", Some(0)),
                make_event(EventKind::Commit, "alice", "2026-12-09T15:00:00Z", Some(0)),
                // Sat 11:00 UTC (day off worked, outside hours)
                make_event(EventKind::Commit, "alice", "2026-12-12T11:00:00Z", Some(0)),
                // Ignored by punchcards: PR merge and issue events
                make_event(EventKind::PrMerged, "alice", "2026-12-09T23:00:00Z", None),
                make_event(EventKind::IssueOpened, "alice", "2026-12-09T23:00:00Z", None),
                make_event(EventKind::IssueComment, "alice", "2026-12-09T23:00:00Z", None),
            ],
            threads: Vec::new(),
            work_week: WorkWeek::default(),
            person_work: HashMap::new(),
        };
        let from = utc("2026-12-07T00:00:00Z");
        let to = utc("2026-12-14T00:00:00Z");
        let cards = Punchcard::cards(&data, from, to, NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(), NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.total, 7);
        assert_eq!(card.out_of_hours, 2); // Tue 17:30 + Sat 11:00
        assert_eq!(card.days_off_worked, 1); // Sat
        assert_eq!(card.zone_label(), "UTC");
        // Working day starts: [09:00 (540), 09:30 (570), 10:00 (600)] -> median 09:30 (570)
        // Working day ends:   [15:00 (900), 16:30 (990), 17:30 (1050)] -> median 16:30 (990)
        assert_eq!(card.usual_span, Some((9 * 60 + 30, 16 * 60 + 30)));
        assert_eq!(card.caption(), "7 events · 29% outside hours · 1 day off worked · usually 09:30 - 16:30");
        assert_eq!(card.slot_tooltip(Slot { day: 0, hour: 10 }), "Mon 10:00 - 11:00 · 1 commit");
        assert_eq!(card.slot_tooltip(Slot { day: 0, hour: 12 }), "Mon 12:00 - 13:00 · nothing");
    }

    #[test]
    fn punchcard_respects_person_offset_zone_label_and_single_day_spillover() {
        let mut person_work = HashMap::new();
        person_work.insert(
            "bob".into(),
            PersonWork {
                work_week: None,
                time_zone: Some("America/New_York".into()),
                time_zone_offset: Some(-5 * 3600),
                absences: vec![Absence {
                    kind: AbsenceKind::Holiday,
                    start: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
                    end: NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
                    half: false,
                }],
            },
        );
        let data = Data {
            people: vec![Person { login: "bob".into(), name: "Bob".into(), avatar: None }],
            // 2026-12-08 02:00 UTC is Mon 2026-12-07 21:00 EST (spills into Mon when viewing Tue)
            events: vec![make_event(EventKind::Commit, "bob", "2026-12-08T02:00:00Z", Some(0))],
            threads: Vec::new(),
            work_week: WorkWeek::default(),
            person_work,
        };
        let cards = Punchcard::cards(
            &data,
            utc("2026-12-08T00:00:00Z"),
            utc("2026-12-09T00:00:00Z"),
            NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 9).unwrap(),
        );
        let card = &cards[0];
        assert_eq!(card.zone_label(), "New York");
        assert_eq!(card.slot_count(Slot { day: 0, hour: 21 }), 1); // Monday 21:00 EST
        assert_eq!(card.rows(Some(1)), vec![0, 1]); // Tue page includes Mon spillover
        assert_eq!(card.time_off.get(&AbsenceKind::Holiday), Some(&2.0));
    }

    #[test]
    fn parses_hhmm_offsets() {
        assert_eq!(parse_hhmm_offset("+0000"), Some(0));
        assert_eq!(parse_hhmm_offset("+0100"), Some(3600));
        assert_eq!(parse_hhmm_offset("-0500"), Some(-18000));
        assert_eq!(parse_hhmm_offset("+0530"), Some(19800));
        assert_eq!(parse_hhmm_offset("bad"), None);
    }
}
