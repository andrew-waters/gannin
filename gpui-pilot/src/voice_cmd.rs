//! App-wide voice command router: turns spoken (or typed) natural-language
//! commands like "show me open PRs from Ian", "start work on ticket 3586", or
//! "open a session and look at the logs for the last 24 hours" into typed
//! `AppCommand` actions executed directly on the active Gannin `Workspace`.
//!
//! Two-tier routing for speed:
//! - Tier 1 (`parse_fast`): instant deterministic local parser (~0ms) for
//!   common navigation, direct issue/PR numbers, and explicit session starts.
//! - Tier 2 (`WarmRouter`): a dedicated persistent headless `claude --model haiku`
//!   process (`--tools ""`, `--no-session-persistence`, stream-json) kept warm
//!   so fuzzy natural-language commands resolve in ~0.5-1.5s using live org,
//!   teammate (`name -> login`), repo, and tab context. Falls back to `agy`
//!   when `claude` isn't installed.

use crate::date_filter::{DateFilter, IssueFilterSpec, PrFilterSpec};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageTarget {
    Dashboard,
    Inbox,
    PullRequests,
    Issues,
    Epics,
    Repositories,
    Projects,
    Releases,
    Actions,
    Everyone,
    Activity,
    Standup,
    WaitingOnYou,
    Schedule,
    Blueprints,
    Scans,
    Sbom,
    Files,
    Settings,
}

impl PageTarget {
    pub fn label(self) -> &'static str {
        match self {
            PageTarget::Dashboard => "Dashboard",
            PageTarget::Inbox => "Inbox",
            PageTarget::PullRequests => "Pull Requests",
            PageTarget::Issues => "Issues",
            PageTarget::Epics => "Epics",
            PageTarget::Repositories => "Repositories",
            PageTarget::Projects => "Projects",
            PageTarget::Releases => "Releases",
            PageTarget::Actions => "Actions",
            PageTarget::Everyone => "Everyone",
            PageTarget::Activity => "Activity",
            PageTarget::Standup => "Standup",
            PageTarget::WaitingOnYou => "Waiting on You",
            PageTarget::Schedule => "Schedule",
            PageTarget::Blueprints => "Blueprints",
            PageTarget::Scans => "Security Scans",
            PageTarget::Sbom => "SBOM",
            PageTarget::Files => "Harness Files",
            PageTarget::Settings => "Settings",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase();
        let s = s.trim_start_matches("the ").trim_end_matches(" page").trim_end_matches(" view").trim();
        match s {
            "dashboard" | "home" => Some(Self::Dashboard),
            "inbox" | "notifications" => Some(Self::Inbox),
            "pr" | "prs" | "pull request" | "pull requests" | "pulls" => Some(Self::PullRequests),
            "issue" | "issues" | "tickets" | "ticket" => Some(Self::Issues),
            "epic" | "epics" => Some(Self::Epics),
            "repo" | "repos" | "repository" | "repositories" => Some(Self::Repositories),
            "project" | "projects" => Some(Self::Projects),
            "release" | "releases" => Some(Self::Releases),
            "ci" | "actions" | "github actions" | "workflows" => Some(Self::Actions),
            "everyone" | "team" | "people" => Some(Self::Everyone),
            "activity" | "punchcard" | "punchcards" | "stampcard" | "stampcards" => Some(Self::Activity),
            "standup" | "stand up" | "stand-up" => Some(Self::Standup),
            "waiting" | "waiting on you" | "waiting on me" | "needs me" => Some(Self::WaitingOnYou),
            "schedule" | "scheduler" | "calendar" => Some(Self::Schedule),
            "blueprint" | "blueprints" | "factory" => Some(Self::Blueprints),
            "scan" | "scans" | "security" | "security scans" => Some(Self::Scans),
            "sbom" | "dependencies" => Some(Self::Sbom),
            "files" | "harness" | "harness files" => Some(Self::Files),
            "settings" | "preferences" | "prefs" => Some(Self::Settings),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppCommand {
    Navigate {
        page: PageTarget,
    },
    FilterPrs(PrFilterSpec),
    FilterIssues(IssueFilterSpec),
    OpenIssue {
        number: i64,
        repo: Option<String>,
    },
    OpenPr {
        number: i64,
        repo: Option<String>,
    },
    WorkOnIssue {
        number: i64,
        repo: Option<String>,
    },
    ReviewPr {
        number: i64,
        repo: Option<String>,
    },
    /// Topic/keyword lookup when the user describes an issue without knowing its number.
    FindIssue {
        query: String,
        work: bool,
        repo: Option<String>,
    },
    /// Topic/keyword lookup when the user describes a PR without knowing its number.
    FindPr {
        query: String,
        review: bool,
        repo: Option<String>,
    },
    OpenAsk {
        title: Option<String>,
        prompt: String,
    },
    SwitchTab {
        query: String,
    },
}

impl AppCommand {
    /// Side-effecting commands that spawn an agent session / worktree ask for
    /// a quick Enter confirmation before launching.
    pub fn needs_confirm(&self) -> bool {
        matches!(
            self,
            Self::WorkOnIssue { .. }
                | Self::ReviewPr { .. }
                | Self::OpenAsk { .. }
                | Self::FindIssue { work: true, .. }
                | Self::FindPr { review: true, .. }
        )
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Navigate { page } => format!("Open {}", page.label()),
            Self::FilterPrs(s) => {
                let mut parts = Vec::new();
                if let Some(st) = &s.state {
                    parts.push(st.clone());
                }
                if let Some(a) = &s.author {
                    parts.push(format!("by {}", if a == "@me" { "me" } else { a.as_str() }));
                }
                if let Some(r) = &s.reviewer {
                    parts.push(format!("reviewer {}", if r == "@me" { "me" } else { r.as_str() }));
                }
                if s.requested_of_me {
                    parts.push("requested of me".into());
                }
                if let Some(r) = &s.repo {
                    parts.push(format!("in {r}"));
                }
                if let Some(st) = &s.status {
                    parts.push(st.clone());
                }
                if let Some(c) = &s.checks {
                    parts.push(format!("checks {c}"));
                }
                if let Some(df) = &s.date {
                    parts.push(df.label());
                }
                if let Some(d) = s.draft {
                    parts.push(if d { "drafts" } else { "non-drafts" }.into());
                }
                if let Some(b) = s.bots {
                    parts.push(if b { "bots only" } else { "hide bots" }.into());
                }
                if let Some(st) = s.stale {
                    parts.push(if st { "stale" } else { "active" }.into());
                }
                if s.min_lines.is_some() || s.max_lines.is_some() {
                    parts.push(match (s.min_lines, s.max_lines) {
                        (Some(lo), Some(hi)) => format!("{lo}–{hi} lines"),
                        (Some(lo), None) => format!("≥{lo} lines"),
                        (None, Some(hi)) => format!("≤{hi} lines"),
                        _ => String::new(),
                    });
                }
                if s.min_files.is_some() || s.max_files.is_some() {
                    parts.push(match (s.min_files, s.max_files) {
                        (Some(lo), Some(hi)) => format!("{lo}–{hi} files"),
                        (Some(lo), None) => format!("≥{lo} files"),
                        (None, Some(hi)) => format!("≤{hi} files"),
                        _ => String::new(),
                    });
                }
                if let Some(h) = s.has_linked_issue {
                    parts.push(if h { "linked issue" } else { "no linked issue" }.into());
                }
                if let Some(mb) = &s.merged_by {
                    parts.push(format!("merged by {}", if mb == "@me" { "me" } else { mb.as_str() }));
                }
                if let Some(br) = &s.branch {
                    parts.push(format!("branch {br}"));
                }
                if let Some(q) = &s.search {
                    parts.push(format!("\"{q}\""));
                }
                if let Some(sort) = &s.sort {
                    parts.push(format!("sort: {sort}"));
                }
                if parts.is_empty() {
                    "Open Pull Requests".into()
                } else {
                    format!("Pull Requests: {}", parts.join(" · "))
                }
            }
            Self::FilterIssues(s) => {
                let mut parts = Vec::new();
                if let Some(st) = &s.state {
                    parts.push(st.clone());
                }
                if s.unassigned == Some(true) {
                    parts.push("unassigned".into());
                } else if let Some(a) = &s.assignee {
                    parts.push(format!("assigned to {}", if a == "@me" { "me" } else { a.as_str() }));
                }
                if let Some(a) = &s.author {
                    parts.push(format!("by {}", if a == "@me" { "me" } else { a.as_str() }));
                }
                if let Some(r) = &s.repo {
                    parts.push(format!("in {r}"));
                }
                if let Some(l) = &s.label {
                    parts.push(format!("label {l}"));
                }
                if let Some(st) = &s.status {
                    parts.push(format!("status {st}"));
                }
                if let Some(b) = &s.board {
                    parts.push(format!("board {b}"));
                }
                if let Some(m) = &s.milestone {
                    parts.push(format!("milestone {m}"));
                }
                if let Some(t) = &s.issue_type {
                    parts.push(format!("type {t}"));
                }
                if let Some(df) = &s.date {
                    parts.push(df.label());
                }
                if let Some(h) = s.has_linked_pr {
                    parts.push(if h { "linked PR" } else { "no linked PR" }.into());
                }
                if let Some(h) = s.has_sub_issues {
                    parts.push(if h { "has sub-issues" } else { "leaf issues" }.into());
                }
                if let Some(q) = &s.search {
                    parts.push(format!("\"{q}\""));
                }
                if let Some(sort) = &s.sort {
                    parts.push(format!("sort: {sort}"));
                }
                if parts.is_empty() {
                    "Open Issues".into()
                } else {
                    format!("Issues: {}", parts.join(" · "))
                }
            }
            Self::OpenIssue { number, repo } => match repo {
                Some(r) => format!("Open issue {r}#{number}"),
                None => format!("Open issue #{number}"),
            },
            Self::OpenPr { number, repo } => match repo {
                Some(r) => format!("Open PR {r}#{number}"),
                None => format!("Open PR #{number}"),
            },
            Self::WorkOnIssue { number, repo } => match repo {
                Some(r) => format!("Start work on {r}#{number}"),
                None => format!("Start work on ticket #{number}"),
            },
            Self::ReviewPr { number, repo } => match repo {
                Some(r) => format!("Review PR {r}#{number}"),
                None => format!("Review PR #{number}"),
            },
            Self::FindIssue { query, work, repo } => {
                let verb = if *work { "Start work on issue" } else { "Find issue" };
                match repo {
                    Some(r) => format!("{verb} \"{query}\" in {r}"),
                    None => format!("{verb} \"{query}\""),
                }
            }
            Self::FindPr { query, review, repo } => {
                let verb = if *review { "Review PR" } else { "Find PR" };
                match repo {
                    Some(r) => format!("{verb} \"{query}\" in {r}"),
                    None => format!("{verb} \"{query}\""),
                }
            }
            Self::OpenAsk { title, prompt } => {
                let preview = title
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let trimmed = prompt.trim();
                        if trimmed.chars().count() > 64 {
                            format!("{}…", trimmed.chars().take(63).collect::<String>())
                        } else {
                            trimmed.to_string()
                        }
                    });
                format!("Open Ask session: {preview}")
            }
            Self::SwitchTab { query } => format!("Switch to tab \"{query}\""),
        }
    }
}

/// Compact live context collected from the active `Workspace` right before
/// routing a voice command.
#[derive(Clone, Debug, Default)]
pub struct ContextSnapshot {
    pub org: Option<String>,
    pub me: Option<String>,
    pub current_page: String,
    /// Currently open drawer, full-page PR, or active session tab (for "this" / "that one").
    pub active_item: Option<String>,
    /// Full `owner/repo` names known to this org/workspace.
    pub repos: Vec<String>,
    /// `(github_login, display_name)` pairs from synced PRs/issues.
    pub people: Vec<(String, String)>,
    /// Titles of currently open session tabs.
    pub tabs: Vec<String>,
    /// Compact summaries of open PRs (`repo#num "title" by @author [tags]`).
    pub open_prs: Vec<String>,
    /// Compact summaries of open issues (`repo#num "title" [tags]`).
    pub open_issues: Vec<String>,
}

impl ContextSnapshot {
    /// Resolves a spoken person reference (`"me"`, `"Ian"`, `"Ian Wood"`,
    /// `"cheeryfella"`) to `"@me"` or a GitHub login when possible.
    pub fn resolve_person(&self, raw: &str) -> String {
        let trimmed = raw.trim().trim_start_matches('@');
        let lower = trimmed.to_ascii_lowercase();
        if matches!(lower.as_str(), "me" | "my" | "myself" | "mine") {
            return "@me".into();
        }
        if let Some(me) = &self.me {
            if me.eq_ignore_ascii_case(trimmed) {
                return "@me".into();
            }
        }
        // 1. Exact login match
        if let Some((login, _)) = self.people.iter().find(|(l, _)| l.eq_ignore_ascii_case(trimmed)) {
            return login.clone();
        }
        // 2. Exact display name match
        if let Some((login, _)) = self.people.iter().find(|(_, n)| !n.is_empty() && n.eq_ignore_ascii_case(trimmed)) {
            return login.clone();
        }
        // 3. First-name or word prefix match on display name (when unique)
        let prefix_hits: Vec<&str> = self
            .people
            .iter()
            .filter(|(_, n)| {
                let nl = n.to_ascii_lowercase();
                nl.split_whitespace().any(|w| w == lower) || nl.starts_with(&lower)
            })
            .map(|(l, _)| l.as_str())
            .collect();
        if prefix_hits.len() == 1 {
            return prefix_hits[0].to_string();
        }
        // 4. Substring match on login or display name (when unique)
        let sub_hits: Vec<&str> = self
            .people
            .iter()
            .filter(|(l, n)| l.to_ascii_lowercase().contains(&lower) || n.to_ascii_lowercase().contains(&lower))
            .map(|(l, _)| l.as_str())
            .collect();
        if sub_hits.len() == 1 {
            return sub_hits[0].to_string();
        }
        trimmed.to_string()
    }

    /// Resolves a short repo name (`"mono"`) to `owner/repo` when known.
    pub fn resolve_repo(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(r) = self.repos.iter().find(|r| r.eq_ignore_ascii_case(trimmed)) {
            return r.clone();
        }
        let short_hits: Vec<&str> = self
            .repos
            .iter()
            .filter(|r| r.rsplit('/').next().unwrap_or(r).eq_ignore_ascii_case(&lower))
            .map(String::as_str)
            .collect();
        if short_hits.len() == 1 {
            return short_hits[0].to_string();
        }
        trimmed.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RouteResult {
    Command(AppCommand),
    Unknown(String),
}

// MARK: - Tier 1: Instant local parser (~0ms)

fn clean_utterance(raw: &str) -> String {
    raw.trim()
        .trim_end_matches(['.', '!', '?'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_number(text: &str) -> Option<i64> {
    let mut digits = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            break;
        }
    }
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

/// Fast local pattern matcher for high-frequency direct commands (~0ms).
/// Returns `None` for richer natural-language utterances so Tier 2 handles them.
pub fn parse_fast(utterance: &str, ctx: &ContextSnapshot) -> Option<AppCommand> {
    let cleaned = clean_utterance(utterance);
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();

    // 1. Direct page navigation ("go to settings", "open inbox", "show blueprints", "settings").
    for prefix in ["go to ", "open ", "show me ", "show ", "switch to ", "take me to "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if let Some(page) = PageTarget::parse(rest) {
                return Some(AppCommand::Navigate { page });
            }
        }
    }
    if let Some(page) = PageTarget::parse(&lower) {
        return Some(AppCommand::Navigate { page });
    }

    // 2. Direct Work on This ("start work on ticket 3586", "work on #3586", "pick up issue 3586").
    for prefix in [
        "start work on ",
        "start working on ",
        "work on ",
        "pick up ",
        "begin work on ",
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let trimmed = rest
                .trim_start_matches("ticket ")
                .trim_start_matches("issue ")
                .trim_start_matches("number ")
                .trim_start_matches('#')
                .trim();
            if trimmed.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(number) = trimmed.parse::<i64>() {
                    return Some(AppCommand::WorkOnIssue { number, repo: None });
                }
            }
            // Handle "ticket number 3586"
            if let Some(after) = rest.strip_prefix("ticket number ").or_else(|| rest.strip_prefix("issue number ")) {
                let digits = after.trim().trim_start_matches('#');
                if digits.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(number) = digits.parse::<i64>() {
                        return Some(AppCommand::WorkOnIssue { number, repo: None });
                    }
                }
            }
        }
    }

    // 3. Direct Review PR ("review pr 1857", "review pull request #1857").
    for prefix in ["review pr ", "review pull request ", "review #", "review "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let digits = rest.trim_start_matches("number ").trim_start_matches('#').trim();
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(number) = digits.parse::<i64>() {
                    return Some(AppCommand::ReviewPr { number, repo: None });
                }
            }
        }
    }

    // 4. Direct open issue / PR by number ("open ticket 3586", "open pr 1857").
    for prefix in ["open ticket ", "open issue ", "show ticket ", "show issue "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let digits = rest.trim_start_matches("number ").trim_start_matches('#').trim();
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(number) = digits.parse::<i64>() {
                    return Some(AppCommand::OpenIssue { number, repo: None });
                }
            }
        }
    }
    for prefix in ["open pr ", "open pull request ", "show pr ", "show pull request "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let digits = rest.trim_start_matches("number ").trim_start_matches('#').trim();
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(number) = digits.parse::<i64>() {
                    return Some(AppCommand::OpenPr { number, repo: None });
                }
            }
        }
    }

    // 5. Direct "open a session and <prompt>" / "new ask <prompt>".
    for prefix in [
        "let's open a session and ",
        "lets open a session and ",
        "open a session and ",
        "open a session to ",
        "start a session and ",
        "start a session to ",
        "open an ask and ",
        "open an ask to ",
        "new ask ",
    ] {
        if lower.starts_with(prefix) {
            let prompt = cleaned[prefix.len()..].trim();
            if !prompt.is_empty() {
                return Some(AppCommand::OpenAsk { title: None, prompt: prompt.to_string() });
            }
        }
    }

    // 6. Simple "open PRs from <person>" / "show me all open PRs from <person>"
    for prefix in [
        "show me all of the open prs from ",
        "show me all the open prs from ",
        "show me all open prs from ",
        "show me open prs from ",
        "show open prs from ",
        "open prs from ",
        "show me all of the open pull requests from ",
        "show me open pull requests from ",
        "open pull requests from ",
        "open prs by ",
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let who = rest.trim();
            if !who.is_empty() && !who.contains(" in ") && !who.contains(" with ") && !who.contains(" from ") && !who.contains(" last ") && !who.contains(" this ") {
                return Some(AppCommand::FilterPrs(PrFilterSpec {
                    state: Some("open".into()),
                    author: Some(ctx.resolve_person(who)),
                    ..Default::default()
                }));
            }
        }
    }

    // 7. Common natural high-frequency shortcuts (~0ms).
    match lower.as_str() {
        "my prs" | "my open prs" | "my pull requests" | "my open pull requests" | "show my prs" | "show me my prs" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                author: Some("@me".into()),
                ..Default::default()
            }));
        }
        "reviews for me" | "what needs my review" | "prs to review" | "needs my review" | "my reviews" | "prs waiting for my review" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                requested_of_me: true,
                ..Default::default()
            }));
        }
        "failing prs" | "failing pull requests" | "broken prs" | "red prs" | "prs with failing checks" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                checks: Some("failing".into()),
                ..Default::default()
            }));
        }
        "stale prs" | "stale pull requests" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                stale: Some(true),
                ..Default::default()
            }));
        }
        "draft prs" | "draft pull requests" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                draft: Some(true),
                ..Default::default()
            }));
        }
        "merged this week" | "prs merged this week" => {
            return Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("merged".into()),
                date: Some(DateFilter::from_preset(crate::date_filter::DateField::Merged, crate::date_filter::DatePreset::ThisWeek)),
                ..Default::default()
            }));
        }
        "my issues" | "my tickets" | "my open issues" | "my open tickets" | "assigned to me" | "tickets assigned to me" => {
            return Some(AppCommand::FilterIssues(IssueFilterSpec {
                state: Some("open".into()),
                assignee: Some("@me".into()),
                ..Default::default()
            }));
        }
        "unassigned issues" | "unassigned tickets" => {
            return Some(AppCommand::FilterIssues(IssueFilterSpec {
                state: Some("open".into()),
                unassigned: Some(true),
                ..Default::default()
            }));
        }
        _ => {}
    }

    let _ = extract_number;
    None
}

// MARK: - Tier 2: Warm headless Haiku/Agy/DirectApi intent router

const SYSTEM_PROMPT: &str = r#"You are Gannin's natural-language intent router. The user speaks casually via macOS voice dictation — they do NOT know or use rigid command syntax. Infer what they actually want to see or do in Gannin and output ONE strict JSON object on one line (no prose, no markdown fences).

Allowed JSON shapes:
1. {"action":"navigate","page":"dashboard|inbox|pull_requests|issues|epics|repositories|projects|releases|actions|everyone|activity|standup|waiting_on_you|schedule|blueprints|scans|sbom|files|settings"}
2. {"action":"filter_prs","state":"open|merged|closed|all|null","author":"<login or @me or null>","reviewer":"<login or @me or null>","requested_of_me":true|false,"repo":"<owner/repo or null>","status":"draft|in review|commented|changes requested|approved|null","checks":"failing|pending|passing|null","search":"<text or null>","date_field":"updated|created|merged|closed|null","date_preset":"today|yesterday|last_24h|last_7d|last_14d|last_30d|this_week|last_week|this_month|last_month|older_than_7d|older_than_14d|older_than_30d|null","after":"YYYY-MM-DD|null","before":"YYYY-MM-DD|null","draft":true|false|null,"bots":true|false|null,"stale":true|false|null,"min_lines":null,"max_lines":null,"min_files":null,"max_files":null,"has_linked_issue":true|false|null,"merged_by":"<login or @me or null>","branch":"<text or null>","sort":"oldest|newest|updated|merged|biggest|smallest|files|repo|author|title|null"}
3. {"action":"filter_issues","state":"open|closed|all|null","assignee":"<login or @me or null>","author":"<login or @me or null>","repo":"<owner/repo or null>","label":"<label or null>","search":"<text or null>","date_field":"updated|created|closed|null","date_preset":"today|yesterday|last_24h|last_7d|last_14d|last_30d|this_week|last_week|this_month|last_month|older_than_7d|older_than_14d|older_than_30d|null","after":"YYYY-MM-DD|null","before":"YYYY-MM-DD|null","board":"<name or null>","status":"<board status or null>","milestone":"<name or null>","issue_type":"<type or null>","unassigned":true|false|null,"has_linked_pr":true|false|null,"has_sub_issues":true|false|null,"sort":"oldest|newest|updated|closed|number|title|repo|status|null"}
4. {"action":"open_issue","number":1234,"repo":"<owner/repo or null>"}  (or if the number isn't in Open Issues: {"action":"open_issue","query":"<topic keywords>","repo":"<owner/repo or null>"})
5. {"action":"open_pr","number":1234,"repo":"<owner/repo or null>"}  (or if the number isn't in Open PRs: {"action":"open_pr","query":"<topic keywords>","repo":"<owner/repo or null>"})
6. {"action":"work_on_issue","number":1234,"repo":"<owner/repo or null>"}  (or {"action":"work_on_issue","query":"<topic keywords>","repo":"<owner/repo or null>"})
7. {"action":"review_pr","number":1234,"repo":"<owner/repo or null>"}  (or {"action":"review_pr","query":"<topic keywords>","repo":"<owner/repo or null>"})
8. {"action":"open_ask","title":"<short 2-5 word title>","prompt":"<clear prompt for the coding agent>"}
9. {"action":"switch_tab","query":"<tab title keywords>"}
10. {"action":"unknown","reason":"<brief reason ONLY if completely unintelligible noise>"}

Intent-inference rules:
- Use Today's date from Context to resolve relative or named dates ("opened in November" -> after:"2026-11-01", before:"2026-11-30", date_field:"created"; "merged this week" -> state:"merged", date_field:"merged", date_preset:"this_week"; "untouched for 2 weeks" -> date_field:"updated", date_preset:"older_than_14d"; "since Monday" -> compute exact YYYY-MM-DD for after).
- Use extended PR/issue filters freely: "big PRs" -> min_lines:500; "small PRs" -> max_lines:100; "hide bots / no dependabot" -> bots:false; "non-drafts" -> draft:false; "without a ticket" -> has_linked_issue:false; "unassigned bugs" -> unassigned:true, issue_type:"bug"; "oldest first" -> sort:"oldest".
- Omit null/unused keys to keep JSON concise.
- Use Open PRs, Open Issues, Open tabs, and Active item to resolve topic descriptions without requiring numbers, and resolve pronouns ("this", "that one") against Active item.
- Handle macOS speech-to-text mishearings ("PRS"/"piers"/"pierce" = PRs, "Canon"/"Ganon" = Gannin, "command tea" = Ask tab, "Mara"/"Marrow" = Marra, "stamp card"/"punch card" = activity, phonetic matches against People and Repos).
- Map teammate names to exact GitHub logins from People, "@me" for "my"/"me"/"I", and short repo names to "owner/repo" from Repos.
- Prefer a helpful best-effort action over "unknown". Output ONLY valid JSON on one line."#;

fn build_user_prompt(utterance: &str, ctx: &ContextSnapshot) -> String {
    let today = chrono::Local::now().format("%Y-%m-%d (%A)").to_string();
    let people = ctx
        .people
        .iter()
        .take(80)
        .map(|(login, name)| if name.is_empty() { login.clone() } else { format!("{name} (@{login})") })
        .collect::<Vec<_>>()
        .join(", ");
    let repos = ctx.repos.iter().take(40).cloned().collect::<Vec<_>>().join(", ");
    let tabs = ctx.tabs.iter().take(20).cloned().collect::<Vec<_>>().join(" | ");
    let active = ctx.active_item.as_deref().unwrap_or("none");
    let prs_block = if ctx.open_prs.is_empty() {
        String::new()
    } else {
        format!("\nOpen PRs:\n- {}", ctx.open_prs.iter().take(35).cloned().collect::<Vec<_>>().join("\n- "))
    };
    let issues_block = if ctx.open_issues.is_empty() {
        String::new()
    } else {
        format!("\nOpen Issues:\n- {}", ctx.open_issues.iter().take(35).cloned().collect::<Vec<_>>().join("\n- "))
    };
    format!(
        "Context: today={today}, org={org}, me={me}, page={page}\nActive item: {active}\nRepos: {repos}\nPeople: {people}\nOpen tabs: {tabs}{prs_block}{issues_block}\n\nSpoken request: {utterance}",
        org = ctx.org.as_deref().unwrap_or("none"),
        me = ctx.me.as_deref().unwrap_or("unknown"),
        page = ctx.current_page,
    )
}

fn parse_date_from_val(val: &Value) -> Option<DateFilter> {
    let obj = val.get("date").filter(|d| d.is_object()).unwrap_or(val);
    let get = |k: &str| {
        obj[k]
            .as_str()
            .or_else(|| val[k].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
    };
    let field = get("date_field").or_else(|| get("field"));
    let preset = get("date_preset").or_else(|| get("preset"));
    let after = get("after").or_else(|| get("since")).or_else(|| get("from"));
    let before = get("before").or_else(|| get("until")).or_else(|| get("to"));
    DateFilter::from_parts(field, preset, after, before)
}

/// Parses the JSON object returned by the fast LLM into a `RouteResult`.
pub fn parse_llm_json(raw: &str, ctx: &ContextSnapshot) -> Result<RouteResult, String> {
    let val = crate::agent::extract_json_value(raw, |v| v.is_object() && v["action"].is_string())
        .ok_or_else(|| format!("Router didn't return a JSON action: {}", raw.trim()))?;
    let action = val["action"].as_str().unwrap_or_default().to_ascii_lowercase();
    let opt_str = |k: &str| {
        val[k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
            .map(str::to_string)
    };
    let opt_bool = |k: &str| val[k].as_bool();
    let opt_i64 = |k: &str| val[k].as_i64().or_else(|| opt_str(k).and_then(|s| s.parse().ok()));
    let opt_query = || opt_str("query").or_else(|| opt_str("title")).or_else(|| opt_str("search"));
    let opt_num = || {
        val["number"]
            .as_i64()
            .or_else(|| opt_str("number").and_then(|s| s.trim_start_matches('#').parse().ok()))
    };
    let opt_person = |k: &str| opt_str(k).map(|p| ctx.resolve_person(&p));
    let opt_repo = |k: &str| opt_str(k).map(|r| ctx.resolve_repo(&r));

    match action.as_str() {
        "navigate" | "open_page" | "go_to" => {
            let page_str = opt_str("page").ok_or("Missing page")?;
            let normalized = page_str.replace('_', " ");
            let page = PageTarget::parse(&normalized).ok_or_else(|| format!("Unknown page: {page_str}"))?;
            Ok(RouteResult::Command(AppCommand::Navigate { page }))
        }
        "filter_prs" | "prs" | "pull_requests" => Ok(RouteResult::Command(AppCommand::FilterPrs(PrFilterSpec {
            state: opt_str("state"),
            author: opt_person("author"),
            reviewer: opt_person("reviewer"),
            requested_of_me: val["requested_of_me"].as_bool().unwrap_or(false),
            repo: opt_repo("repo"),
            status: opt_str("status"),
            checks: opt_str("checks"),
            search: opt_str("search"),
            date: parse_date_from_val(&val),
            draft: opt_bool("draft"),
            bots: opt_bool("bots"),
            stale: opt_bool("stale"),
            min_lines: opt_i64("min_lines"),
            max_lines: opt_i64("max_lines"),
            min_files: opt_i64("min_files"),
            max_files: opt_i64("max_files"),
            has_linked_issue: opt_bool("has_linked_issue"),
            merged_by: opt_person("merged_by"),
            branch: opt_str("branch"),
            sort: opt_str("sort"),
        }))),
        "filter_issues" | "issues" | "tickets" => Ok(RouteResult::Command(AppCommand::FilterIssues(IssueFilterSpec {
            state: opt_str("state"),
            assignee: opt_person("assignee"),
            author: opt_person("author"),
            repo: opt_repo("repo"),
            label: opt_str("label"),
            search: opt_str("search"),
            date: parse_date_from_val(&val),
            board: opt_str("board"),
            status: opt_str("status"),
            milestone: opt_str("milestone"),
            issue_type: opt_str("issue_type").or_else(|| opt_str("type")),
            unassigned: opt_bool("unassigned"),
            has_linked_pr: opt_bool("has_linked_pr"),
            has_sub_issues: opt_bool("has_sub_issues"),
            sort: opt_str("sort"),
        }))),
        "open_issue" | "find_issue" => {
            if let Some(number) = opt_num() {
                Ok(RouteResult::Command(AppCommand::OpenIssue { number, repo: opt_repo("repo") }))
            } else if let Some(query) = opt_query() {
                Ok(RouteResult::Command(AppCommand::FindIssue { query, work: false, repo: opt_repo("repo") }))
            } else {
                Err("Missing issue number or topic".into())
            }
        }
        "open_pr" | "find_pr" => {
            if let Some(number) = opt_num() {
                Ok(RouteResult::Command(AppCommand::OpenPr { number, repo: opt_repo("repo") }))
            } else if let Some(query) = opt_query() {
                Ok(RouteResult::Command(AppCommand::FindPr { query, review: false, repo: opt_repo("repo") }))
            } else {
                Err("Missing PR number or topic".into())
            }
        }
        "work_on_issue" | "start_work" => {
            if let Some(number) = opt_num() {
                Ok(RouteResult::Command(AppCommand::WorkOnIssue { number, repo: opt_repo("repo") }))
            } else if let Some(query) = opt_query() {
                Ok(RouteResult::Command(AppCommand::FindIssue { query, work: true, repo: opt_repo("repo") }))
            } else {
                Err("Missing issue number or topic".into())
            }
        }
        "review_pr" | "start_review" => {
            if let Some(number) = opt_num() {
                Ok(RouteResult::Command(AppCommand::ReviewPr { number, repo: opt_repo("repo") }))
            } else if let Some(query) = opt_query() {
                Ok(RouteResult::Command(AppCommand::FindPr { query, review: true, repo: opt_repo("repo") }))
            } else {
                Err("Missing PR number or topic".into())
            }
        }
        "open_ask" | "ask" | "new_ask" | "open_session" => {
            let prompt = opt_str("prompt").ok_or("Missing prompt for Ask session")?;
            Ok(RouteResult::Command(AppCommand::OpenAsk { title: opt_str("title"), prompt }))
        }
        "switch_tab" | "open_tab" | "focus_tab" => {
            let query = opt_str("query").ok_or("Missing tab query")?;
            Ok(RouteResult::Command(AppCommand::SwitchTab { query }))
        }
        "unknown" => Ok(RouteResult::Unknown(opt_str("reason").unwrap_or_else(|| "Couldn't map that to a Gannin action.".into()))),
        other => Err(format!("Unsupported action: {other}")),
    }
}

struct WarmClaude {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for WarmClaude {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl WarmClaude {
    fn spawn() -> Result<Self, String> {
        let args = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--model",
            "haiku",
            "--append-system-prompt",
            SYSTEM_PROMPT,
        ];
        let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
        let line = format!("command -v claude >/dev/null 2>&1 || exit 127; exec claude {}", quoted.join(" "));
        let folder = crate::paths::app_dir().join("voice-router");
        let _ = std::fs::create_dir_all(&folder);
        let mut cmd = Command::new(crate::paths::shell());
        cmd.args(["-l", "-i", "-c", &line])
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, _) in std::env::vars() {
            if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE_") {
                cmd.env_remove(key);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start voice router: {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin on voice router")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("No stdout on voice router")?);
        Ok(Self { child, stdin, stdout })
    }

    fn query(&mut self, prompt: &str) -> Result<String, String> {
        let msg = json!({
            "type": "user",
            "message": { "role": "user", "content": prompt }
        });
        writeln!(self.stdin, "{msg}").map_err(|e| format!("Router write failed: {e}"))?;
        self.stdin.flush().map_err(|e| format!("Router flush failed: {e}"))?;

        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).map_err(|e| format!("Router read failed: {e}"))?;
            if n == 0 {
                return Err("Voice router process exited".into());
            }
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if v["type"].as_str() == Some("result") {
                let text = v["result"].as_str().unwrap_or_default().trim().to_string();
                if v["is_error"].as_bool() == Some(true) || text.is_empty() {
                    return Err(if text.is_empty() { "Voice router returned empty result".into() } else { text });
                }
                return Ok(text);
            }
        }
    }
}

static WARM: OnceLock<Mutex<Option<WarmClaude>>> = OnceLock::new();

fn warm_pool() -> &'static Mutex<Option<WarmClaude>> {
    WARM.get_or_init(|| Mutex::new(None))
}

/// Pre-warms the fast Haiku router in the background when the HUD opens so
/// the first natural-language command responds quickly.
pub fn prewarm() {
    std::thread::spawn(|| {
        let Ok(mut guard) = warm_pool().lock() else { return };
        if guard.is_none() {
            if let Ok(proc) = WarmClaude::spawn() {
                *guard = Some(proc);
            }
        }
    });
}

fn query_warm_claude(prompt: &str) -> Result<String, String> {
    let mut guard = warm_pool().lock().map_err(|_| "Router lock poisoned".to_string())?;
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(WarmClaude::spawn()?);
        }
        let res = guard.as_mut().unwrap().query(prompt);
        match res {
            Ok(text) => return Ok(text),
            Err(err) => {
                // Drop dead process and retry once with a fresh warm instance.
                *guard = None;
                if attempt == 1 {
                    return Err(err);
                }
            }
        }
    }
    Err("Voice router failed".into())
}

/// Picks a real fast (or deeper) `agy` model ID from `agy models`, or `None`
/// to let `agy` use the user's configured default instead of failing on a
/// hardcoded alias.
pub fn preferred_agy_model(deep: bool) -> Option<String> {
    let ids: Vec<String> = crate::agent::models_for(crate::agent::Provider::Agy)
        .into_iter()
        .filter_map(|(_, id)| id)
        .collect();
    if deep {
        for needle in ["sonnet-5-5-medium", "sonnet", "hydrogen-medium", "helium-medium", "medium"] {
            if let Some(m) = ids.iter().find(|id| id.to_ascii_lowercase().contains(needle)) {
                return Some(m.clone());
            }
        }
        return None;
    }
    for needle in ["hydrogen-low", "helium-low", "carbon-low", "neon-low", "flash"] {
        if let Some(m) = ids.iter().find(|id| id.to_ascii_lowercase().contains(needle)) {
            return Some(m.clone());
        }
    }
    ids.iter()
        .find(|id| {
            let l = id.to_ascii_lowercase();
            l.ends_with("-low") && !l.contains("opus")
        })
        .cloned()
}

pub(crate) fn query_agy_json(system: &str, prompt: &str, deep: bool) -> Result<String, String> {
    use base64::Engine;
    let combined = format!("{system}\n\n{prompt}");
    let encoded = base64::engine::general_purpose::STANDARD.encode(combined);
    let model_flag = preferred_agy_model(deep)
        .map(|m| format!(" --model {}", shell_quote(&m)))
        .unwrap_or_default();
    let trust = crate::agent::agy_trust_shell(r#""$PWD""#);
    let script = format!(
        "command -v agy >/dev/null 2>&1 || {{ echo 'Neither claude nor agy CLI is installed.' >&2; exit 127; }}\n{trust}\nPROMPT=$(printf %s '{encoded}' | base64 -d)\nexec agy --output-format json --disable-slash-commands{model_flag} -p=\"$PROMPT\"\n"
    );
    let folder = crate::paths::app_dir().join("voice-router");
    let _ = std::fs::create_dir_all(&folder);
    let mut cmd = Command::new(crate::paths::shell());
    cmd.args(["-l", "-i", "-c", "bash -s"])
        .current_dir(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start agy: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(val) = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object())) {
        if val["status"].as_str() == Some("ERROR") {
            let err = val["error"].as_str().unwrap_or("agy returned an error");
            return Err(err.lines().next().unwrap_or(err).to_string());
        }
        if let Some(text) = val["result"].as_str().or_else(|| val["response"].as_str()).or_else(|| val["text"].as_str()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
        return Ok(val.to_string());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("No response from agy").to_string())
}

/// Routes a spoken or typed command using Tier 1 (instant local match) first,
/// falling back to Tier 2 (respecting the user's Voice Engine preference:
/// Local Model, Direct API, or warm Haiku with `agy` fallback). Run off the main thread.
pub fn route(utterance: &str, ctx: &ContextSnapshot) -> Result<RouteResult, String> {
    if let Some(cmd) = parse_fast(utterance, ctx) {
        return Ok(RouteResult::Command(cmd));
    }
    let prompt = build_user_prompt(utterance, ctx);
    let prefs = crate::dictate::prefs();
    let raw = match prefs.voice_engine {
        crate::dictate::VoiceEngine::LocalModel => {
            crate::voice_convo::call_local_model(&prefs.local_endpoint, &prefs.local_model, SYSTEM_PROMPT, &prompt)?
        }
        crate::dictate::VoiceEngine::DirectApi => crate::voice_convo::call_direct_api_with_system(SYSTEM_PROMPT, &prompt)
            .or_else(|_| query_warm_claude(&prompt))
            .or_else(|e| query_agy_json(SYSTEM_PROMPT, &prompt, false).map_err(|agy_e| format!("{e} (agy fallback: {agy_e})")))?,
        crate::dictate::VoiceEngine::FastCli | crate::dictate::VoiceEngine::Marra => query_warm_claude(&prompt)
            .or_else(|e| query_agy_json(SYSTEM_PROMPT, &prompt, false).map_err(|agy_e| format!("{e} (agy fallback: {agy_e})")))?,
    };
    parse_llm_json(&raw, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx() -> ContextSnapshot {
        ContextSnapshot {
            org: Some("ctrl-hub".into()),
            me: Some("andrew-waters".into()),
            current_page: "Dashboard".into(),
            active_item: Some("PR ctrl-hub/mono#1857 \"IAM: serve every iam operation\" by @cheeryfella".into()),
            repos: vec!["ctrl-hub/mono".into(), "ctrl-hub/product".into()],
            people: vec![
                ("cheeryfella".into(), "Ian Wood".into()),
                ("sarah-dev".into(), "Sarah Jones".into()),
                ("andrew-waters".into(), "Andrew Waters".into()),
            ],
            tabs: vec!["Review mono#1857".into(), "Ask: Logs".into()],
            open_prs: vec!["ctrl-hub/mono#1857 \"IAM: serve every iam operation\" by @cheeryfella (Ian Wood) [review-requested, checks:passing]".into()],
            open_issues: vec!["ctrl-hub/product#4327 \"Monthly seat ledger by class and pool\" [assigned:@me]".into()],
        }
    }

    #[test]
    fn tier1_parses_navigation_tickets_prs_and_asks_instantly() {
        let ctx = sample_ctx();
        assert_eq!(parse_fast("go to settings", &ctx), Some(AppCommand::Navigate { page: PageTarget::Settings }));
        assert_eq!(parse_fast("open inbox.", &ctx), Some(AppCommand::Navigate { page: PageTarget::Inbox }));
        assert_eq!(
            parse_fast("start work on ticket number 3586", &ctx),
            Some(AppCommand::WorkOnIssue { number: 3586, repo: None })
        );
        assert_eq!(
            parse_fast("work on #3586", &ctx),
            Some(AppCommand::WorkOnIssue { number: 3586, repo: None })
        );
        assert_eq!(
            parse_fast("review PR 1857", &ctx),
            Some(AppCommand::ReviewPr { number: 1857, repo: None })
        );
        assert_eq!(
            parse_fast("let's open a session and have a look at the logs for the last 24 hours", &ctx),
            Some(AppCommand::OpenAsk {
                title: None,
                prompt: "have a look at the logs for the last 24 hours".into(),
            })
        );
        assert_eq!(
            parse_fast("show me all of the open PRs from Ian", &ctx),
            Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                author: Some("cheeryfella".into()),
                ..Default::default()
            }))
        );
    }

    #[test]
    fn resolves_names_and_repos_and_parses_llm_json() {
        let ctx = sample_ctx();
        assert_eq!(ctx.resolve_person("Ian"), "cheeryfella");
        assert_eq!(ctx.resolve_person("Ian Wood"), "cheeryfella");
        assert_eq!(ctx.resolve_person("my"), "@me");
        assert_eq!(ctx.resolve_repo("mono"), "ctrl-hub/mono");

        let json = r#"{"action":"filter_prs","state":"open","author":"Ian","repo":"mono","requested_of_me":true,"bots":false,"min_lines":500,"date_field":"updated","date_preset":"last_7d","sort":"biggest"}"#;
        assert_eq!(
            parse_llm_json(json, &ctx).unwrap(),
            RouteResult::Command(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                author: Some("cheeryfella".into()),
                requested_of_me: true,
                repo: Some("ctrl-hub/mono".into()),
                date: Some(DateFilter::from_preset(
                    crate::date_filter::DateField::Updated,
                    crate::date_filter::DatePreset::Last7d,
                )),
                bots: Some(false),
                min_lines: Some(500),
                sort: Some("biggest".into()),
                ..Default::default()
            }))
        );

        let issue_json = r#"{"action":"filter_issues","state":"open","unassigned":true,"issue_type":"bug","date_field":"created","after":"2026-11-01","before":"2026-11-30","sort":"oldest"}"#;
        assert_eq!(
            parse_llm_json(issue_json, &ctx).unwrap(),
            RouteResult::Command(AppCommand::FilterIssues(IssueFilterSpec {
                state: Some("open".into()),
                unassigned: Some(true),
                issue_type: Some("bug".into()),
                date: DateFilter::from_parts(Some("created"), None, Some("2026-11-01"), Some("2026-11-30")),
                sort: Some("oldest".into()),
                ..Default::default()
            }))
        );

        let ask = "```json\n{\"action\":\"open_ask\",\"title\":\"Logs (24h)\",\"prompt\":\"Inspect logs from the last 24 hours\"}\n```";
        assert_eq!(
            parse_llm_json(ask, &ctx).unwrap(),
            RouteResult::Command(AppCommand::OpenAsk {
                title: Some("Logs (24h)".into()),
                prompt: "Inspect logs from the last 24 hours".into(),
            })
        );

        let topic_issue = r#"{"action":"work_on_issue","query":"seat ledger","repo":"product"}"#;
        assert_eq!(
            parse_llm_json(topic_issue, &ctx).unwrap(),
            RouteResult::Command(AppCommand::FindIssue {
                query: "seat ledger".into(),
                work: true,
                repo: Some("ctrl-hub/product".into()),
            })
        );

        let topic_pr = r#"{"action":"review_pr","query":"IAM oapi"}"#;
        assert_eq!(
            parse_llm_json(topic_pr, &ctx).unwrap(),
            RouteResult::Command(AppCommand::FindPr {
                query: "IAM oapi".into(),
                review: true,
                repo: None,
            })
        );

        assert_eq!(
            parse_fast("my open PRs", &ctx),
            Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                author: Some("@me".into()),
                ..Default::default()
            }))
        );
        assert_eq!(
            parse_fast("stale PRs", &ctx),
            Some(AppCommand::FilterPrs(PrFilterSpec {
                state: Some("open".into()),
                stale: Some(true),
                ..Default::default()
            }))
        );
    }
}
