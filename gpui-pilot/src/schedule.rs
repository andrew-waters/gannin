//! The scheduler (docs/scheduler.md): what claude does unattended, kept on
//! this Mac only (`schedule.json` in the app's folder), and run only while
//! the app is open. Four kinds of thing:
//!
//! - Review windows: spans of the week when reviews of pull requests asked
//!   of you start by themselves, and post by themselves.
//! - Issue starts: Work on This on an issue at a set time.
//! - Sequences: issues one after another, each to completion (its PR open,
//!   checks passing, bots' comments dealt with) before the next.
//! - Recurring prompts: an Ask at a time on given weekdays.
//!
//! Times missed while the app was closed aren't caught up: they're marked
//! missed. Unattended pull requests keep at least the gap apart: a hook
//! holds `gh pr create` until the gap since the last has passed, and the
//! app tells the session when to go ahead.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How late a start can be and still run, else it's missed.
pub const GRACE_MINUTES: i64 = 10;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct IssueRef {
    pub id: String,
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub url: String,
}

impl IssueRef {
    pub fn label(&self) -> String {
        format!("#{} {}", self.number, self.title)
    }
}

/// Where a scheduled run is: waiting, started (its session's launch id),
/// done, failed or missed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum RunState {
    #[default]
    Waiting,
    Started { launch: String, at: DateTime<Utc> },
    Done { launch: String, at: DateTime<Utc> },
    Failed { reason: String, at: DateTime<Utc> },
    Missed { at: DateTime<Utc> },
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReviewWindow {
    pub id: String,
    pub name: String,
    /// 0 is Monday.
    pub weekdays: Vec<u32>,
    /// Minutes after midnight, local.
    pub start: u32,
    pub length: u32,
    #[serde(default)]
    pub paused: bool,
    /// Whether its reviews approve by themselves, and when.
    #[serde(default)]
    pub approve: crate::approve::ApproveRules,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::agent::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Harness repo (`owner/repo`) this review window covers; `None`
    /// applies across harnesses (legacy/shared windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// Skip pull requests opened by bots (`author_is_bot` or `[bot]`/`-bot` logins).
    #[serde(default = "default_true")]
    pub exclude_bots: bool,
}

impl Default for ReviewWindow {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            weekdays: Vec::new(),
            start: 0,
            length: 0,
            paused: false,
            approve: Default::default(),
            provider: None,
            model: None,
            harness: None,
            exclude_bots: true,
        }
    }
}

/// Whether a pull request was opened by a bot account or bot-named login.
pub fn is_bot_pr(author_is_bot: bool, author: Option<&str>) -> bool {
    author_is_bot
        || author.is_some_and(|login| {
            let lower = login.trim().to_ascii_lowercase();
            lower.ends_with("[bot]") || lower.ends_with("-bot")
        })
}

impl ReviewWindow {
    /// Picks the active window covering `harness`, preferring an explicit
    /// match over an unscoped (`None`) fallback.
    pub fn pick<'a>(windows: &'a [Self], harness: &str) -> Option<&'a Self> {
        windows.iter().find(|w| w.harness.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(harness))).or_else(|| windows.iter().find(|w| w.harness.is_none()))
    }

    /// Whether this window should appear on a Schedule page viewing `harness`.
    pub fn visible_in(&self, harness: Option<&str>) -> bool {
        match (self.harness.as_deref(), harness) {
            (None, _) | (_, None) => true,
            (Some(h), Some(current)) => h.eq_ignore_ascii_case(current),
        }
    }

    /// Whether a pull request authored by `(author_is_bot, author)` is eligible
    /// for automatic review under this window.
    pub fn allows_pr(&self, author_is_bot: bool, author: Option<&str>) -> bool {
        !self.exclude_bots || !is_bot_pr(author_is_bot, author)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct IssueStart {
    pub id: String,
    pub issue: IssueRef,
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub run: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::agent::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Sequence {
    pub id: String,
    pub name: String,
    pub start: DateTime<Utc>,
    pub items: Vec<IssueRef>,
    /// Each item's run, in step with `items`.
    #[serde(default)]
    pub runs: Vec<RunState>,
    #[serde(default)]
    pub paused: bool,
    /// Minutes from one item's start to the next's, at the least: the
    /// next starts once the one before is done and this long has passed.
    #[serde(default = "default_interval")]
    pub interval: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::agent::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

fn default_interval() -> u32 {
    120
}

impl Sequence {
    /// When each item starts, or is planned to: as it ran, else an interval
    /// after the one before.
    pub fn planned(&self) -> Vec<DateTime<Utc>> {
        let mut out = Vec::with_capacity(self.items.len());
        let mut at = self.start;
        for i in 0..self.items.len() {
            if let Some(RunState::Started { at: ran, .. } | RunState::Done { at: ran, .. }) = self.runs.get(i) {
                if i > 0 {
                    at = *ran;
                }
            }
            out.push(at);
            at += Duration::minutes(self.interval.max(5) as i64);
        }
        out
    }
}

/// What's on a day, for the page and for picking a free time: each
/// thing's kind, id, title, start and length (minutes), its run's state,
/// whether it's paused, and its place in a sequence.
#[derive(Clone, Debug)]
pub struct Busy {
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub start: u32,
    pub length: u32,
    pub status: &'static str,
    pub paused: bool,
    pub place: Option<(usize, usize)>,
    /// The issue it works on, for its readiness.
    pub issue: Option<String>,
}

pub fn status_of(run: &RunState) -> &'static str {
    match run {
        RunState::Waiting => "",
        RunState::Started { .. } => "running",
        RunState::Done { .. } => "done",
        RunState::Failed { .. } => "failed",
        RunState::Missed { .. } => "missed",
    }
}

fn local(at: DateTime<Utc>) -> (NaiveDate, u32) {
    let l = at.with_timezone(&Local);
    (l.date_naive(), (l.time().signed_duration_since(NaiveTime::MIN).num_minutes()) as u32)
}

impl Schedule {
    /// Items on `date`, filtering review windows to `harness` when set.
    pub fn busy_for(&self, date: NaiveDate, harness: Option<&str>) -> Vec<Busy> {
        let today = Local::now().date_naive();
        let weekday = date.weekday().num_days_from_monday();
        let mut out = Vec::new();
        for w in self.windows.iter().filter(|w| w.weekdays.contains(&weekday) && w.visible_in(harness)) {
            out.push(Busy { kind: "window", id: w.id.clone(), title: w.name.clone(), start: w.start, length: w.length, status: "", paused: w.paused, place: None, issue: None });
        }
        for st in &self.starts {
            let (d, m) = local(st.at);
            if d == date {
                out.push(Busy { kind: "start", id: st.id.clone(), title: st.issue.label(), start: m, length: 90, status: status_of(&st.run), paused: st.paused, place: None, issue: Some(st.issue.id.clone()) });
            }
        }
        for q in &self.sequences {
            let planned = q.planned();
            for (i, (item, at)) in q.items.iter().zip(planned).enumerate() {
                let (d, m) = local(at);
                if d == date {
                    let run = q.runs.get(i).cloned().unwrap_or_default();
                    out.push(Busy { kind: "sequence", id: q.id.clone(), title: item.label(), start: m, length: q.interval.max(15).saturating_sub(5), status: status_of(&run), paused: q.paused, place: Some((i + 1, q.items.len())), issue: Some(item.id.clone()) });
                }
            }
        }
        for p in self.prompts.iter().filter(|p| p.weekdays.contains(&weekday)) {
            let status = if date <= today {
                self.ran.iter().rev().find(|r| r.item == p.id && local(r.at).0 == date).map(|r| match r.outcome.as_str() {
                    "missed" => "missed",
                    "failed" => "failed",
                    _ => "done",
                })
            } else {
                None
            };
            out.push(Busy { kind: "prompt", id: p.id.clone(), title: p.name.clone(), start: p.start, length: 20, status: status.unwrap_or(""), paused: p.paused, place: None, issue: None });
        }
        out.sort_by_key(|b| b.start);
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub text: String,
    /// Path of a prompt document in the harness (`prompts/<name>.md`), when
    /// sourced from the harness; `text` is optional additional context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_prompt: Option<String>,
    /// Harness repo (`owner/repo`) that owns `source_prompt`, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_harness: Option<String>,
    pub weekdays: Vec<u32>,
    pub start: u32,
    #[serde(default)]
    pub paused: bool,
    /// The day it last ran (or was missed), so it's once a day.
    #[serde(default)]
    pub last: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::agent::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// A prompt read from a harness `prompts/*.md` file: its body without front
/// matter, and any skills listed in its front matter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPrompt {
    pub body: String,
    pub skills: Vec<String>,
}

fn parse_resolved_prompt(path: &str, raw: &str, harness_repo: &str, branch: &str) -> ResolvedPrompt {
    if let Some(doc) = crate::harness_doc::parse(path, raw, harness_repo, branch) {
        return ResolvedPrompt { body: doc.body().trim().to_string(), skills: doc.skills() };
    }
    let text = raw.trim_start();
    let body = if let Some(rest) = text.strip_prefix("---") {
        rest.find("\n---").map(|end| rest[end + 4..].trim()).unwrap_or(text.trim())
    } else {
        text.trim()
    };
    ResolvedPrompt { body: body.to_string(), skills: Vec::new() }
}

/// Reads a harness prompt `path` (`prompts/<name>.md`) from `org`'s
/// `harness_repo` snapshot, falling back to `local_harness` on disk when set.
pub fn resolve_harness_prompt(org: &str, harness_repo: &str, path: &str, local_harness: Option<&std::path::Path>) -> Option<ResolvedPrompt> {
    if let Some(snapshot) = crate::harness_git::snapshot(org, harness_repo) {
        if let Some(raw) = snapshot.file(path) {
            return Some(parse_resolved_prompt(path, raw, &snapshot.repo, &snapshot.branch));
        }
    }
    let local = local_harness?.join(path);
    let raw = std::fs::read_to_string(local).ok()?;
    Some(parse_resolved_prompt(path, &raw, harness_repo, "main"))
}

/// Combines a sourced harness prompt's body (filling `{{branch}}` and
/// `{{title}}`), any listed skills, and optional additional context.
pub fn combine_prompt(sourced_body: &str, skills: &[String], extra_context: &str, title: &str, branch: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let base = sourced_body.trim().replace("{{branch}}", branch).replace("{{title}}", title);
    if !base.is_empty() {
        parts.push(base);
    }
    if !skills.is_empty() {
        parts.push(format!("Skills to use: {}.", skills.join(", ")));
    }
    let extra = extra_context.trim();
    if !extra.is_empty() {
        if parts.is_empty() {
            parts.push(extra.to_string());
        } else {
            parts.push(format!("## Additional context\n\n{extra}"));
        }
    }
    parts.join("\n\n")
}

fn default_auto_approve_max_risk() -> Option<String> {
    Some("low".into())
}

fn default_re_review_settle_seconds() -> u64 {
    60
}

fn default_re_review_max_rounds() -> u32 {
    5
}

/// What causes an unattended auto-review to start another revision round after
/// posting a comment or requesting changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReReviewTrigger {
    /// Automatically re-review whenever new commits are pushed since the last reviewed head.
    #[default]
    OnNewCommits,
    /// Only re-review automatically when the author explicitly re-requests your review on GitHub.
    OnReRequest,
    /// Never automatically re-review after the initial review round.
    Off,
}

impl ReReviewTrigger {
    pub const ALL: [ReReviewTrigger; 3] = [
        ReReviewTrigger::OnNewCommits,
        ReReviewTrigger::OnReRequest,
        ReReviewTrigger::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReReviewTrigger::OnNewCommits => "On new commits",
            ReReviewTrigger::OnReRequest => "On re-request",
            ReReviewTrigger::Off => "Off (manual)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ReReviewTrigger::OnNewCommits => "Automatically re-review after new commits are pushed to a PR that wasn't approved yet, waiting for the settle delay first.",
            ReReviewTrigger::OnReRequest => "Only automatically re-review when the author explicitly re-requests your review on GitHub.",
            ReReviewTrigger::Off => "Post only the initial unattended review; trigger follow-up rounds manually with Review Again.",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    /// Minutes between unattended pull requests.
    pub gap_minutes: u32,
    pub paused_all: bool,
    /// The old global switch, now each window's: a schedule saved with it on
    /// carries over (see `Schedule::migrate`). Still written, as false:
    /// builds from before per-window rules need it to read the file.
    #[serde(default)]
    pub approve_by_itself: bool,
    /// At most this many window reviews at once.
    pub reviews_at_once: usize,
    /// Maximum merge risk level allowed for auto-approval when a review window
    /// doesn't set its own limit: `"off"`, `"low"` (default), `"medium"`,
    /// `"high"`, or `"any"`.
    #[serde(default = "default_auto_approve_max_risk")]
    pub auto_approve_max_risk: Option<String>,
    /// When to automatically re-review a PR after an unattended comment or
    /// changes-requested round.
    #[serde(default)]
    pub re_review_trigger: ReReviewTrigger,
    /// Seconds to wait after the latest commit/update is spotted before
    /// starting an automatic re-review (avoids firing mid-push-burst).
    #[serde(default = "default_re_review_settle_seconds")]
    pub re_review_settle_seconds: u64,
    /// Keep running follow-up revision rounds until approval even after the
    /// review window that started the review has ended.
    #[serde(default = "default_true")]
    pub re_review_finish_outside_window: bool,
    /// Maximum automatic review rounds per PR (`0` = unlimited).
    #[serde(default = "default_re_review_max_rounds")]
    pub re_review_max_rounds: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gap_minutes: 30,
            paused_all: false,
            approve_by_itself: false,
            reviews_at_once: 2,
            auto_approve_max_risk: default_auto_approve_max_risk(),
            re_review_trigger: ReReviewTrigger::OnNewCommits,
            re_review_settle_seconds: default_re_review_settle_seconds(),
            re_review_finish_outside_window: true,
            re_review_max_rounds: default_re_review_max_rounds(),
        }
    }
}

/// What ran, for the page's past blocks.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Ran {
    pub item: String,
    pub title: String,
    pub at: DateTime<Utc>,
    /// started, missed, failed, posted
    pub outcome: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Schedule {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub windows: Vec<ReviewWindow>,
    #[serde(default)]
    pub starts: Vec<IssueStart>,
    #[serde(default)]
    pub sequences: Vec<Sequence>,
    #[serde(default)]
    pub prompts: Vec<Prompt>,
    #[serde(default)]
    pub ran: Vec<Ran>,
    /// When the last unattended pull request was let through.
    #[serde(default)]
    pub last_pr: Option<DateTime<Utc>>,
    /// Each scheduled issue's scouting, by its id.
    #[serde(default)]
    pub readiness: std::collections::BTreeMap<String, Readiness>,
    /// The file was there but couldn't be read: this is an empty stand-in,
    /// and saving it would replace what's there, so `save` won't.
    #[serde(skip)]
    pub unreadable: bool,
}

/// A decision a scout found the work needs, its options (the first
/// recommended, when it said), and the answer given.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Decision {
    pub question: String,
    pub options: Vec<(String, String)>,
    #[serde(default)]
    pub recommended: Option<usize>,
    #[serde(default)]
    pub answer: Option<String>,
}

/// What scouting an issue found when it was scheduled, so its run starts
/// with the decisions made: notes for the session, decisions to answer and
/// blockers to clear.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Readiness {
    /// scouting, ready, needs, blocked, failed
    pub state: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub blockers: Vec<String>,
    #[serde(default)]
    pub scouted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub error: Option<String>,
    /// Submitted from Waiting on you: decided, off the list.
    #[serde(default)]
    pub submitted: bool,
    /// Blockers submitted without clearing, told to the session as known.
    #[serde(default)]
    pub acknowledged: Vec<String>,
}

impl Readiness {
    /// Submit: what's unanswered takes the recommended option (or "your
    /// call"), blockers left become known ones for the session, and it's
    /// ready.
    pub fn submit(&mut self) {
        for d in &mut self.decisions {
            if d.answer.is_none() {
                d.answer = Some(d.recommended.and_then(|r| d.options.get(r)).map(|o| o.0.clone()).unwrap_or_else(|| "Your call".into()));
            }
        }
        self.acknowledged.append(&mut self.blockers);
        self.submitted = true;
        self.state = "ready".into();
    }

    /// Ready once every decision has an answer and nothing blocks it.
    pub fn settle(&mut self) {
        if self.state == "scouting" || self.state == "failed" {
            return;
        }
        self.state = if !self.blockers.is_empty() {
            "blocked".into()
        } else if self.decisions.iter().any(|d| d.answer.is_none()) {
            "needs".into()
        } else {
            "ready".into()
        };
    }

    pub fn is_ready(&self) -> bool {
        self.state == "ready"
    }

    /// What goes in the session's brief: the scout's notes and the
    /// decisions made.
    pub fn brief(&self) -> String {
        let mut out = String::from("\n## Prepared when it was scheduled\n\nThis issue was scouted when it was scheduled, and its decisions were made then. Follow them.\n");
        if !self.notes.trim().is_empty() {
            out.push_str(&format!("\n### Notes\n\n{}\n", self.notes.trim()));
        }
        let made: Vec<String> = self.decisions.iter().filter_map(|d| Some(format!("- {}: {}", d.question, d.answer.as_ref()?))).collect();
        if !made.is_empty() {
            out.push_str(&format!("\n### Decisions made\n\n{}\n", made.join("\n")));
        }
        if !self.acknowledged.is_empty() {
            out.push_str(&format!(
                "\n### Known blockers\n\nThe scout found these and they were accepted as they are: work around them, and say in the pull request how.\n\n{}\n",
                self.acknowledged.iter().map(|b| format!("- {b}")).collect::<Vec<_>>().join("\n")
            ));
        }
        out
    }
}

pub fn folder() -> PathBuf {
    crate::paths::app_dir()
}

fn path() -> PathBuf {
    folder().join("schedule.json")
}

/// Where unattended sessions ask to open a pull request, and are let.
pub fn gap_dir() -> PathBuf {
    folder().join("pr-gap")
}

impl Schedule {
    /// The schedule, or an empty one when there's no file yet. A file that's
    /// there but can't be read or parsed gives an empty one marked
    /// unreadable, which is never saved over it.
    pub fn load() -> Self {
        let mut s = match std::fs::read(path()) {
            Ok(bytes) => Self::parse(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                eprintln!("schedule.json couldn't be read, so it won't be saved over: {e}");
                Self { unreadable: true, ..Default::default() }
            }
        };
        s.migrate();
        s
    }

    pub(crate) fn parse(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_else(|e| {
            eprintln!("schedule.json couldn't be parsed, so it won't be saved over: {e}");
            Self { unreadable: true, ..Default::default() }
        })
    }

    /// A schedule saved with the old global Approve by itself on: every
    /// window approves, with no conditions, as it did.
    pub(crate) fn migrate(&mut self) {
        if std::mem::take(&mut self.settings.approve_by_itself) {
            for w in &mut self.windows {
                w.approve.enabled = true;
            }
        }
    }

    /// A window's last runs, newest first.
    pub fn ran_for(&self, item: &str, count: usize) -> Vec<&Ran> {
        self.ran.iter().rev().filter(|r| r.item == item).take(count).collect()
    }

    pub fn save(&self) {
        if self.unreadable {
            return;
        }
        let path = path();
        let _ = std::fs::create_dir_all(folder());
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn note(&mut self, item: &str, title: &str, outcome: &str, note: &str) {
        self.ran.push(Ran { item: item.into(), title: title.into(), at: Utc::now(), outcome: outcome.into(), note: note.into() });
        let keep = self.ran.len().saturating_sub(500);
        self.ran.drain(..keep);
    }

    /// All review windows open now (across any harness).
    pub fn windows_now(&self, now: DateTime<Local>) -> Vec<&ReviewWindow> {
        let day = now.weekday().num_days_from_monday();
        let minute = now.time().signed_duration_since(NaiveTime::MIN).num_minutes() as u32;
        self.windows.iter().filter(|w| !w.paused && w.weekdays.contains(&day) && w.start <= minute && minute < w.start + w.length).collect()
    }

    /// Provider and model configured for the first waiting scheduled run covering `issue_id`.
    pub fn scout_prefs(&self, issue_id: &str) -> (Option<crate::agent::Provider>, Option<String>) {
        if let Some(st) = self.starts.iter().find(|s| s.issue.id == issue_id && s.run == RunState::Waiting) {
            return (st.provider, st.model.clone());
        }
        if let Some(q) = self.sequences.iter().find(|q| q.items.iter().any(|it| it.id == issue_id)) {
            return (q.provider, q.model.clone());
        }
        (None, None)
    }
}

/// A local date and minute as an instant.
pub fn at(date: NaiveDate, minute: u32) -> DateTime<Utc> {
    let time = NaiveTime::from_hms_opt(minute / 60, minute % 60, 0).unwrap_or(NaiveTime::MIN);
    Local.from_local_datetime(&date.and_time(time)).earliest().map(|t| t.with_timezone(&Utc)).unwrap_or_else(Utc::now)
}

/// Whether a time that's come should run now, or was missed.
pub fn due(when: DateTime<Utc>, now: DateTime<Utc>) -> Option<bool> {
    if when > now {
        None
    } else {
        Some(now - when <= Duration::minutes(GRACE_MINUTES))
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string().to_lowercase()
}

/// The PreToolUse hook that spaces unattended pull requests: `gh pr create`
/// waits until the gap since the last has passed (or the app has let this
/// session go), and asks to be told when.
pub fn gap_hook(launch_id: &str, gap_minutes: u32) -> String {
    let dir = gap_dir().to_string_lossy().replace('\'', "'\\''");
    format!(
        r#"input=$(cat); dir='{dir}'; id='{launch_id}'; gap={gap}
printf %s "$input" | grep -Eq '"tool_name": ?"Bash"' || exit 0
printf %s "$input" | grep -Eq '"command": ?"[^"]*gh pr create' || exit 0
mkdir -p "$dir/requests" "$dir/allow"
now=$(date +%s); last=$(cat "$dir/last" 2>/dev/null || echo 0)
if [ -e "$dir/allow/$id" ] || [ $((now - last)) -ge $((gap * 60)) ]; then
  rm -f "$dir/allow/$id" "$dir/requests/$id"; printf %s "$now" > "$dir/last"; exit 0
fi
printf %s "$now" > "$dir/requests/$id"
printf '{{"hookSpecificOutput":{{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Gannin spaces unattended pull requests %s minutes apart, and another opened recently. Wait without opening this one: Gannin will tell you here when to go ahead."}}}}' "$gap"
exit 0"#,
        gap = gap_minutes
    )
}

/// What an unattended session is told, ahead of its brief.
pub const UNATTENDED: &str = "\n## Nobody is watching\n\nThis session was started by Gannin's schedule, and nobody is watching it. Don't stop to ask questions: make the choice a careful teammate would, and say what you chose and why in the pull request's description. Take the work as far as a pull request that's ready for review; never merge it.\n";

/// An issue's open sub-issues, in the order set on GitHub (the local
/// cache knows only each one's parent). Read only.
pub fn sub_issues_in_order(token: &str, issue_id: &str) -> Result<Vec<IssueRef>, String> {
    let data = crate::github::graphql(
        token,
        "query($id: ID!) { node(id: $id) { ... on Issue { subIssues(first: 100) { nodes { id number title url state repository { nameWithOwner } } } } } }",
        serde_json::json!({ "id": issue_id }),
    )
    .map_err(|e| e.to_string())?;
    Ok(data["node"]["subIssues"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["state"] == "OPEN")
        .filter_map(|n| {
            Some(IssueRef {
                id: n["id"].as_str()?.into(),
                repo: n["repository"]["nameWithOwner"].as_str()?.into(),
                number: n["number"].as_i64()?,
                title: n["title"].as_str().unwrap_or("").into(),
                url: n["url"].as_str().unwrap_or("").into(),
            })
        })
        .collect())
}

/// Every scheduled issue still to run, with no scouting yet.
pub fn unscouted(s: &Schedule) -> Vec<IssueRef> {
    let mut out: Vec<IssueRef> = Vec::new();
    let waiting = s.starts.iter().filter(|x| x.run == RunState::Waiting).map(|x| x.issue.clone()).chain(
        s.sequences.iter().flat_map(|q| q.items.iter().enumerate().filter(|(i, _)| q.runs.get(*i).is_none_or(|r| *r == RunState::Waiting)).map(|(_, it)| it.clone())),
    );
    for issue in waiting {
        if !s.readiness.contains_key(&issue.id) && !out.iter().any(|o| o.id == issue.id) {
            out.push(issue);
        }
    }
    out
}

/// Scouts an issue in its harness, read only: notes for the session, the
/// decisions it needs (with options, the recommended one first), and what
/// blocks it. Blocking; a few minutes.
/// The issue's title, text and recent comments, read for the scout (it
/// can't run gh itself under its read-only rules).
fn issue_text(issue: &IssueRef) -> Option<String> {
    let token = crate::auth::token()?;
    let (owner, name) = issue.repo.split_once('/')?;
    let data = crate::github::graphql(
        &token,
        "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { title body comments(last: 30) { nodes { author { login } body } } } } }",
        serde_json::json!({ "owner": owner, "name": name, "number": issue.number }),
    )
    .ok()?;
    let i = &data["repository"]["issue"];
    let comments: Vec<String> = i["comments"]["nodes"].as_array().into_iter().flatten().filter_map(|c| Some(format!("@{}: {}", c["author"]["login"].as_str().unwrap_or("someone"), c["body"].as_str()?.trim()))).collect();
    Some(format!("# {}\n\n{}\n\n## Comments\n\n{}", i["title"].as_str()?, i["body"].as_str().unwrap_or("").trim(), if comments.is_empty() { "None.".into() } else { comments.join("\n\n") }))
}

/// On `server` when the harness is there, as the session would run.
pub fn scout(harness: &std::path::Path, issue: &IssueRef, server: Option<&crate::servers::Server>, provider: Option<crate::agent::Provider>, model: Option<&str>) -> Readiness {
    let text = issue_text(issue).unwrap_or_else(|| "(Gannin couldn't read it: work from the title and the code.)".into());
    let prompt = format!(
        "Scout {repo}#{n}, \"{title}\" ({url}), ahead of an unattended Claude Code session that will work on it later with nobody watching. Don't change anything. The issue, as it is now:\n\n{text}\n\nRead the code it touches (the code repos are under projects/, or this checkout if it's the repo).\n\nFind what that session would otherwise have to stop and ask: choices the issue leaves open that a person should make (scope, approach, naming, behaviour), each with two to four options, the one you'd recommend first. Leave out choices a careful engineer would just make. Also list blockers: what would stop the work outright (missing access, another issue that must land first, an unclear requirement no option settles).\n\nEnd your reply with one fenced ```json block: {{\"notes\": \"<what the session should know: where the code is, how it fits, risks; Markdown>\", \"decisions\": [{{\"question\": \"<the question>\", \"options\": [{{\"label\": \"<short>\", \"description\": \"<what it means>\"}}], \"recommended\": 0}}], \"blockers\": [\"<what blocks it>\"]}}. Use [] for none.",
        repo = issue.repo,
        n = issue.number,
        title = issue.title,
        url = issue.url,
        text = text
    );
    let now = Utc::now();
    match crate::work_flow::ask_agent_on(provider.unwrap_or_else(crate::agent::default_provider), server, harness, &prompt, model, std::time::Duration::from_secs(15 * 60)) {
        Ok(reply) => {
            let parsed = crate::agent::extract_json_value(&reply, |v| {
                v.is_object() && (v["notes"].is_string() || v["decisions"].is_array() || v["blockers"].is_array())
            });
            let Some(v) = parsed else {
                return Readiness { state: "failed".into(), error: Some("The scout gave no findings.".into()), scouted_at: Some(now), ..Default::default() };
            };
            let decisions = v["decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| {
                    Some(Decision {
                        question: d["question"].as_str()?.to_string(),
                        options: d["options"].as_array().into_iter().flatten().filter_map(|o| Some((o["label"].as_str()?.to_string(), o["description"].as_str().unwrap_or("").to_string()))).collect(),
                        recommended: d["recommended"].as_u64().map(|r| r as usize),
                        answer: None,
                    })
                })
                .collect();
            let mut r = Readiness {
                state: String::new(),
                notes: v["notes"].as_str().unwrap_or("").to_string(),
                decisions,
                blockers: v["blockers"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect(),
                scouted_at: Some(now),
                error: None,
                ..Default::default()
            };
            r.settle();
            r
        }
        Err(e) => Readiness { state: "failed".into(), error: Some(e), scouted_at: Some(now), ..Default::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_provider_and_model_round_trip() {
        // Legacy schedule entries without provider/model/exclude_bots stay readable.
        let legacy: Schedule = serde_json::from_str(r#"{"windows":[{"id":"w1","name":"Reviews","weekdays":[0],"start":540,"length":60}]}"#).unwrap();
        assert_eq!(legacy.windows[0].provider, None);
        assert_eq!(legacy.windows[0].model, None);
        assert!(legacy.windows[0].exclude_bots);

        let mut sched = Schedule::default();
        sched.starts.push(IssueStart {
            id: "s1".into(),
            issue: IssueRef { id: "i1".into(), repo: "org/repo".into(), number: 12, title: "Fix".into(), url: String::new() },
            at: Utc::now(),
            paused: false,
            run: RunState::Waiting,
            provider: Some(crate::agent::Provider::Agy),
            model: Some("gemini-4-hydrogen-high".into()),
        });
        let json = serde_json::to_string(&sched).unwrap();
        let read: Schedule = serde_json::from_str(&json).unwrap();
        assert_eq!(read.scout_prefs("i1"), (Some(crate::agent::Provider::Agy), Some("gemini-4-hydrogen-high".into())));
    }

    #[test]
    fn review_windows_filter_and_activate_per_harness() {
        let now = Local.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap(); // Monday 10:00 (weekday 0, min 600)
        let monday = now.date_naive();
        let sched = Schedule {
            windows: vec![
                ReviewWindow { id: "a".into(), name: "Harness A".into(), weekdays: vec![0], start: 540, length: 120, harness: Some("ctrl-hub/harness".into()), ..Default::default() },
                ReviewWindow { id: "b".into(), name: "Harness B".into(), weekdays: vec![0], start: 540, length: 120, harness: Some("andrew-waters/gannin".into()), ..Default::default() },
                ReviewWindow { id: "c".into(), name: "Shared".into(), weekdays: vec![0], start: 540, length: 120, harness: None, ..Default::default() },
            ],
            ..Default::default()
        };
        let active: Vec<ReviewWindow> = sched.windows_now(now).into_iter().cloned().collect();
        assert_eq!(active.len(), 3);
        let a_titles: Vec<String> = sched.busy_for(monday, Some("ctrl-hub/harness")).into_iter().map(|b| b.title).collect();
        assert_eq!(a_titles, vec!["Harness A", "Shared"]);
        let b_titles: Vec<String> = sched.busy_for(monday, Some("ANDREW-WATERS/GANNIN")).into_iter().map(|b| b.title).collect();
        assert_eq!(b_titles, vec!["Harness B", "Shared"]);
        assert_eq!(ReviewWindow::pick(&active, "ctrl-hub/harness").map(|w| w.id.as_str()), Some("a"));
        assert_eq!(ReviewWindow::pick(&active, "andrew-waters/gannin").map(|w| w.id.as_str()), Some("b"));
        assert_eq!(ReviewWindow::pick(&active, "other/harness").map(|w| w.id.as_str()), Some("c"));
        let only_a = vec![sched.windows[0].clone()];
        assert_eq!(ReviewWindow::pick(&only_a, "andrew-waters/gannin"), None);

        // Bot PR exclusion.
        let win = &sched.windows[0];
        assert!(win.allows_pr(false, Some("alice")));
        assert!(!win.allows_pr(true, Some("dependabot")));
        assert!(!win.allows_pr(false, Some("renovate[bot]")));
        assert!(!win.allows_pr(false, Some("ctrl-hub-bot")));
        let allow_bots = ReviewWindow { exclude_bots: false, ..Default::default() };
        assert!(allow_bots.allows_pr(true, Some("dependabot[bot]")));
    }

    #[test]
    fn prompt_source_and_combine() {
        // Legacy recurring prompts without source_prompt remain readable.
        let legacy: Schedule = serde_json::from_str(r#"{"prompts":[{"id":"p1","name":"Check","text":"Do X","weekdays":[0],"start":540}]}"#).unwrap();
        assert_eq!(legacy.prompts[0].source_prompt, None);
        assert_eq!(legacy.prompts[0].source_harness, None);

        let sourced = Prompt {
            id: "p2".into(),
            name: "Daily triage".into(),
            text: "Focus on P0s.".into(),
            source_prompt: Some("prompts/daily-triage.md".into()),
            source_harness: Some("acme/harness".into()),
            weekdays: vec![0, 2, 4],
            start: 540,
            paused: false,
            last: None,
            provider: None,
            model: None,
        };
        let sched = Schedule { prompts: vec![sourced], ..Default::default() };
        let read: Schedule = serde_json::from_str(&serde_json::to_string(&sched).unwrap()).unwrap();
        assert_eq!(read.prompts[0].source_prompt.as_deref(), Some("prompts/daily-triage.md"));
        assert_eq!(read.prompts[0].source_harness.as_deref(), Some("acme/harness"));

        let parsed = parse_resolved_prompt(
            "prompts/daily-triage.md",
            "---\ntype: prompt\nsummary: Daily check\nskills: [triage, analytics]\n---\n\n# Daily triage\n\nRun {{title}} on {{branch}}.",
            "acme/harness",
            "main",
        );
        assert_eq!(parsed.body, "# Daily triage\n\nRun {{title}} on {{branch}}.");
        assert_eq!(parsed.skills, vec!["triage", "analytics"]);

        assert_eq!(
            combine_prompt(&parsed.body, &parsed.skills, "Focus on P0s.", "Daily triage", "ask-2026-11-30"),
            "# Daily triage\n\nRun Daily triage on ask-2026-11-30.\n\nSkills to use: triage, analytics.\n\n## Additional context\n\nFocus on P0s."
        );
        assert_eq!(combine_prompt("Check open PRs.", &[], "", "PR check", "b1"), "Check open PRs.");
        assert_eq!(combine_prompt("", &[], "Fallback only", "PR check", "b1"), "Fallback only");
    }
}
