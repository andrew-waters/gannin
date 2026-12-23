//! Review with Claude, as Gannin's `PullRequestReview`: the result claude
//! ends its reply with (read from its transcript), and posting it to GitHub
//! once the person has gone through it and confirmed.
//!
//! Posting keeps Gannin's rules: only Comment on your own PR; comments go
//! inline only on lines the diff shows, everything else in the body as
//! "- `path:line`: comment"; the PR's comments and reviews are fetched again
//! just before posting, and findings they already make are left out; an
//! identical review isn't posted twice.

use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub path: String,
    pub line: Option<i64>,
    pub comment: String,
    pub severity: Option<String>,
    pub category: Option<String>,
    pub suggestion: Option<String>,
}

impl Finding {
    /// Gannin's key for a finding: path, line and the comment's start.
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.path, self.line.unwrap_or(0), self.comment.chars().take(60).collect::<String>())
    }

    /// blocker 0, major 1, minor 2 (and unknown), nit 3.
    pub fn rank(&self) -> u8 {
        match self.severity.as_deref() {
            Some("blocker") => 0,
            Some("major") => 1,
            Some("nit") => 3,
            _ => 2,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewResult {
    pub headline: Option<String>,
    pub summary: String,
    pub verdict: Option<String>,
    pub effort: Option<i64>,
    pub findings: Vec<Finding>,
    /// The change in areas, in the order to read them.
    pub walkthrough: Vec<Area>,
    /// What happens when the changed code runs, step by step.
    pub flow: Vec<String>,
    /// Review threads claude says are now dealt with.
    pub resolved: Vec<String>,
    /// The team's learnings that shaped this review.
    pub applied: Vec<Applied>,
    /// Explanations people gave in the PR that later reviews should know.
    pub learnings: Vec<Suggested>,
    /// When claude gave it, from the transcript.
    pub at: Option<chrono::DateTime<chrono::Utc>>,
    /// The merge risk claude graded, and the acceptance criteria it checked.
    pub risk: Option<crate::risk::Risk>,
}

impl ReviewResult {
    /// Whether posting `other` would say what posting this one did: the same
    /// summary and verdict, and the same findings in any order, each equal in
    /// every field (severity and suggestion are posted too). The walkthrough,
    /// flow, resolved threads, learnings and the rest are only shown in
    /// Gannin, so a re-run that differs only there isn't news to the PR's
    /// author.
    pub fn posts_same(&self, other: &Self) -> bool {
        self.summary == other.summary
            && self.verdict == other.verdict
            && self.findings.len() == other.findings.len()
            && self.findings.iter().all(|f| other.findings.contains(f))
            && other.findings.iter().all(|f| self.findings.contains(f))
    }
}

/// When the review's posted content was last new: `since` carried over to a
/// `new` result that posts what `previous` did (`previous`'s own time when
/// there's no `since`, as for a panel opened with a result already read),
/// else the new result's own time. A post counts as of the latest result when
/// it's at or after this, so a re-run that says the same doesn't turn a posted
/// review back into one not posted.
pub fn content_since(previous: Option<&ReviewResult>, since: Option<chrono::DateTime<chrono::Utc>>, new: &ReviewResult) -> Option<chrono::DateTime<chrono::Utc>> {
    match previous {
        Some(previous) if previous.posts_same(new) => since.or(previous.at),
        _ => new.at,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub title: String,
    pub summary: Option<String>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub learning: String,
    pub path: Option<String>,
    pub line: Option<i64>,
    pub note: String,
    pub concern: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggested {
    pub path: String,
    pub line: Option<i64>,
    pub end_line: Option<i64>,
    pub rule: String,
    pub reason: Option<String>,
    pub source: Option<String>,
    pub author: Option<String>,
}

impl ReviewResult {
    /// The area a file is in, by its index, else None.
    pub fn area_of(&self, path: &str) -> Option<usize> {
        self.walkthrough.iter().position(|a| a.files.iter().any(|f| f == path))
    }
}

/// The agent's transcript for a session, across Claude Code and `agy`.
pub(crate) fn transcript_path(claude_id: &str) -> Option<PathBuf> {
    crate::agent::transcript_path(claude_id)
}

/// The review in the agent's last reply: its last ```json block, read
/// leniently so one bad finding never loses the rest.
pub fn read_result(claude_id: &str) -> Option<ReviewResult> {
    let path = transcript_path(claude_id)?;
    let entries = crate::agent::read_transcript_entries(&path)?;
    // The newest reply with a review in it, not just the last reply: told
    // something after the review ("post the review"), the agent answers
    // without the block, and the review must still show.
    entries.into_iter().rev().find_map(|entry| {
        if entry.role != crate::agent::Role::Assistant {
            return None;
        }
        let text: Vec<&str> = entry
            .blocks
            .iter()
            .filter_map(|b| match b {
                crate::agent::Block::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        if text.is_empty() {
            return None;
        }
        parse(&text.join("\n")).map(|r| ReviewResult { at: entry.timestamp, ..r })
    })
}

/// What the agent is doing, from the end of its transcript: the tool it last
/// used and on what, or "Writing the review" once it's replying.
pub fn activity(claude_id: &str) -> Option<String> {
    let path = transcript_path(claude_id)?;
    let entries = crate::agent::read_transcript_entries(&path)?;
    let entry = entries
        .into_iter()
        .rev()
        .find(|e| e.role == crate::agent::Role::Assistant || (e.role == crate::agent::Role::User && e.is_plain_prompt))?;
    if entry.role == crate::agent::Role::User {
        return Some("Reading your message".into());
    }
    match entry.blocks.last()? {
        crate::agent::Block::Text(_) => Some("Writing the review".into()),
        crate::agent::Block::ToolUse { name, input, .. } => {
            let what = crate::agent::tool_detail(name, input)
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(90)
                .collect::<String>();
            Some(if what.is_empty() { name.clone() } else { format!("{name}: {what}") })
        }
        crate::agent::Block::ToolResult { .. } => None,
    }
}

pub fn parse(reply: &str) -> Option<ReviewResult> {
    let value = crate::agent::extract_json_value(reply, |v| v.is_object() && v["summary"].is_string() && v["findings"].is_array())?;
    let summary = value["summary"].as_str()?.to_string();
    let text = |v: &Value| v.as_str().map(str::to_string).filter(|s| !s.is_empty());
    let findings = value["findings"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            Some(Finding {
                path: f["path"].as_str()?.to_string(),
                line: f["line"].as_i64(),
                comment: f["comment"].as_str()?.to_string(),
                severity: text(&f["severity"]),
                category: text(&f["category"]),
                suggestion: text(&f["suggestion"]),
            })
        })
        .collect();
    let walkthrough = value["walkthrough"]
        .as_array()
        .map(|areas| {
            areas
                .iter()
                .filter_map(|a| {
                    Some(Area {
                        title: a["title"].as_str()?.to_string(),
                        summary: text(&a["summary"]),
                        files: a["files"].as_array().map(|f| f.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ReviewResult {
        headline: text(&value["headline"]),
        summary,
        verdict: text(&value["verdict"]),
        effort: value["effort"].as_i64().map(|e| e.clamp(1, 5)),
        findings,
        walkthrough,
        flow: value["flow"].as_array().map(|a| a.iter().filter_map(text).collect()).unwrap_or_default(),
        resolved: value["resolved"].as_array().map(|a| a.iter().filter_map(text).collect()).unwrap_or_default(),
        applied: value["applied"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| {
                        Some(Applied {
                            learning: l["learning"].as_str()?.to_string(),
                            path: text(&l["path"]),
                            line: l["line"].as_i64(),
                            note: l["note"].as_str().unwrap_or_default().to_string(),
                            concern: text(&l["concern"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        at: None,
        risk: crate::risk::parse(&value),
        learnings: value["learnings"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| {
                        Some(Suggested {
                            path: l["path"].as_str()?.to_string(),
                            line: l["line"].as_i64(),
                            end_line: l["end_line"].as_i64(),
                            rule: l["rule"].as_str()?.to_string(),
                            reason: text(&l["reason"]),
                            source: text(&l["source"]),
                            author: text(&l["author"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

// MARK: - GitHub's REST API

fn rest(token: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let mut config = format!(
        "header = \"Authorization: Bearer {token}\"\nheader = \"Accept: application/vnd.github+json\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"\nheader = \"User-Agent: gannin-gpui-pilot\"\n"
    );
    if let Some(body) = body {
        config.push_str("header = \"Content-Type: application/json\"\n");
        config.push_str(&format!("data = \"{}\"\n", body.to_string().replace('\\', "\\\\").replace('"', "\\\"")));
    }
    let mut child = Command::new(crate::paths::curl())
        .args(["-sS", "--max-time", "60", "-X", method, "-w", "\n%{http_code}", "-K", "-"])
        .arg(format!("https://api.github.com/{path}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    let status: u16 = code.trim().parse().unwrap_or(0);
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(value)
    } else {
        Err(value["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("GitHub answered {status}")))
    }
}

/// Every page of a list endpoint, up to 30.
fn rest_pages(token: &str, path: &str) -> Result<Vec<Value>, String> {
    let mut all = Vec::new();
    for page in 1..=30 {
        let separator = if path.contains('?') { '&' } else { '?' };
        let items = rest(token, "GET", &format!("{path}{separator}per_page=100&page={page}"), None)?;
        let items = items.as_array().cloned().unwrap_or_default();
        let done = items.len() < 100;
        all.extend(items);
        if done {
            break;
        }
    }
    Ok(all)
}

/// A comment already on the PR, for the duplicate check.
#[derive(Clone, Debug)]
struct Existing {
    path: String,
    line: Option<i64>,
    is_old: bool,
    outdated: bool,
    mine: bool,
    body: String,
}

/// What posting needs from GitHub: the head commit, who wrote the PR, which
/// lines each file's diff shows, and what's already been said.
pub struct Snapshot {
    pub head_sha: String,
    /// The PR's GraphQL node ID, which a thread's PR is checked against.
    pub node_id: String,
    pub author: String,
    pub author_is_bot: bool,
    pub viewer: String,
    /// Lines added and removed, and files changed, when GitHub gave them.
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changed_files: Option<i64>,
    /// path -> new-side line numbers the diff shows.
    lines: std::collections::HashMap<String, HashSet<i64>>,
    /// path -> its unified diff, for the lines around a comment.
    patches: std::collections::HashMap<String, String>,
    comments: Vec<Existing>,
    /// Earlier reviews' bodies.
    reviews: Vec<(String, String, String, String)>,
}

impl Snapshot {
    /// A made-up PR for the Review Preview: no GitHub call. `lines` are the
    /// new-side lines each file's diff shows.
    pub fn sample(own: bool, lines: &[(&str, std::ops::RangeInclusive<i64>)]) -> Self {
        Self {
            head_sha: "0000000".into(),
            node_id: String::new(),
            author: if own { "you".into() } else { "someone".into() },
            author_is_bot: false,
            viewer: "you".into(),
            additions: Some(40),
            deletions: Some(12),
            changed_files: Some(lines.len() as i64),
            lines: lines.iter().map(|(path, range)| (path.to_string(), range.clone().collect())).collect(),
            patches: Default::default(),
            comments: Vec::new(),
            reviews: Vec::new(),
        }
    }

    pub fn is_own(&self) -> bool {
        self.author.eq_ignore_ascii_case(&self.viewer)
    }

    /// The diff's lines ending at new-side `line` of `path`, up to `before`
    /// more above it within its hunk, as GitHub shows above a review
    /// comment: each line's mark (' ', '+' or '-'), its new-side number
    /// (none for a removed line) and its text. Empty when the diff doesn't
    /// show the line.
    pub fn context(&self, path: &str, line: i64, before: usize) -> Vec<(char, Option<i64>, String)> {
        let Some(patch) = self.patches.get(path) else { return Vec::new() };
        let mut hunk: Vec<(char, Option<i64>, String)> = Vec::new();
        let mut new = 0i64;
        for raw in patch.lines() {
            if let Some(header) = raw.strip_prefix("@@") {
                // "@@ -12,7 +12,9 @@": the new side starts at 12.
                new = header.split_whitespace().find_map(|part| part.strip_prefix('+')).and_then(|n| n.split(',').next()?.parse().ok()).unwrap_or(1);
                hunk.clear();
                continue;
            }
            let mark = raw.chars().next().unwrap_or(' ');
            let text = raw.get(1..).unwrap_or("").to_string();
            match mark {
                '-' => hunk.push(('-', None, text)),
                '\\' => {}
                _ => {
                    hunk.push((if mark == '+' { '+' } else { ' ' }, Some(new), text));
                    if new == line {
                        let from = hunk.len().saturating_sub(before + 1);
                        return hunk[from..].to_vec();
                    }
                    new += 1;
                }
            }
        }
        Vec::new()
    }
}

/// The new-side line numbers a unified diff shows.
fn shown_lines(patch: &str) -> HashSet<i64> {
    let mut lines = HashSet::new();
    let mut new = 0i64;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            new = rest.split_whitespace().find_map(|r| r.strip_prefix('+')).and_then(|r| r.split(',').next()).and_then(|n| n.parse().ok()).unwrap_or(0);
            continue;
        }
        match line.chars().next() {
            Some('-') => {}
            Some('\\') => {}
            _ => {
                lines.insert(new);
                new += 1;
            }
        }
    }
    lines
}

pub fn snapshot(token: &str, repo: &str, number: i64) -> Result<Snapshot, String> {
    let pr = rest(token, "GET", &format!("repos/{repo}/pulls/{number}"), None)?;
    let viewer = rest(token, "GET", "user", None)?["login"].as_str().unwrap_or_default().to_string();
    let files = rest_pages(token, &format!("repos/{repo}/pulls/{number}/files"))?;
    let lines = files
        .iter()
        .filter_map(|f| Some((f["filename"].as_str()?.to_string(), shown_lines(f["patch"].as_str().unwrap_or("")))))
        .collect();
    let patches = files.iter().filter_map(|f| Some((f["filename"].as_str()?.to_string(), f["patch"].as_str()?.to_string()))).collect();
    let comments = rest_pages(token, &format!("repos/{repo}/pulls/{number}/comments"))?
        .iter()
        .filter_map(|c| {
            Some(Existing {
                path: c["path"].as_str()?.to_string(),
                line: c["line"].as_i64().or(c["original_line"].as_i64()),
                is_old: c["side"].as_str().or(c["original_side"].as_str()) == Some("LEFT"),
                outdated: c["line"].is_null(),
                mine: c["user"]["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(&viewer)),
                body: c["body"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    let reviews = rest_pages(token, &format!("repos/{repo}/pulls/{number}/reviews"))?
        .iter()
        .filter(|r| !r["submitted_at"].is_null())
        .map(|r| {
            (
                r["user"]["login"].as_str().unwrap_or_default().to_string(),
                r["state"].as_str().unwrap_or_default().to_string(),
                r["commit_id"].as_str().unwrap_or_default().to_string(),
                r["body"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    Ok(Snapshot {
        head_sha: pr["head"]["sha"].as_str().unwrap_or_default().to_string(),
        node_id: pr["node_id"].as_str().unwrap_or_default().to_string(),
        author: pr["user"]["login"].as_str().unwrap_or_default().to_string(),
        author_is_bot: pr["user"]["type"] == "Bot",
        viewer,
        additions: pr["additions"].as_i64(),
        deletions: pr["deletions"].as_i64(),
        changed_files: pr["changed_files"].as_i64(),
        lines,
        patches,
        comments,
        reviews,
    })
}

/// Lower-case words, with suggestion blocks taken out.
fn words(text: &str) -> Vec<String> {
    let mut kept = String::new();
    let mut in_suggestion = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```suggestion") {
            in_suggestion = true;
            continue;
        }
        if in_suggestion && line.trim_start().starts_with("```") {
            in_suggestion = false;
            continue;
        }
        if !in_suggestion {
            kept.push_str(line);
            kept.push(' ');
        }
    }
    kept.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Gannin's "much the same": the finding's words inside the comment, or
/// four or more words each with 80% overlap.
fn similar(finding: &str, comment: &str) -> bool {
    let (a, b) = (words(finding), words(comment));
    let joined = a.join(" ");
    if joined.len() >= 20 && b.join(" ").contains(&joined) {
        return true;
    }
    if a.len() < 4 || b.len() < 4 {
        return false;
    }
    let (sa, sb): (HashSet<&String>, HashSet<&String>) = (a.iter().collect(), b.iter().collect());
    let shared = sa.intersection(&sb).count() as f64;
    let all = sa.union(&sb).count() as f64;
    all > 0.0 && shared / all >= 0.8
}

/// Whether a posted body is this review's own: it holds its summary,
/// after the merge risk (or first, as reviews were posted before the risk
/// led). Never count it as an earlier review: its body findings would be
/// left out of the post as already said.
fn ours(body: &str, summary: &str) -> bool {
    let summary = summary.trim();
    !summary.is_empty() && body.contains(summary)
}

impl Snapshot {
    /// Whether a comment near the line, or an earlier review's body, already
    /// says it.
    fn said(&self, finding: &Finding, summary: &str) -> bool {
        let near = self.comments.iter().any(|c| {
            c.path == finding.path
                && !c.is_old
                && (!c.outdated || c.mine)
                && finding.line.is_none_or(|l| c.line.is_some_and(|cl| (cl - l).abs() <= 3))
                && similar(&finding.comment, &c.body)
        });
        let in_body = self.reviews.iter().filter(|(_, _, _, body)| !ours(body, summary)).any(|(_, _, _, body)| {
            body.lines().any(|line| {
                let Some(rest) = line.strip_prefix("- `") else { return false };
                let Some((location, text)) = rest.split_once("`: ") else { return false };
                location.split(':').next() == Some(finding.path.as_str()) && similar(&finding.comment, text)
            })
        });
        near || in_body
    }
}

/// The review as it'd be posted: inline comments, the body, and findings
/// left out because they're already said.
pub struct Draft {
    pub body: String,
    pub comments: Vec<(String, i64, String)>,
    pub left_out: Vec<Finding>,
}

/// `risk` is the merge risk as the review panel assessed it (with the
/// team's sensitive paths and the criteria floors), put after the summary.
pub fn draft(result: &ReviewResult, dismissed: &HashSet<String>, snapshot: &Snapshot, risk: Option<&crate::risk::Risk>) -> Draft {
    let mut general = Vec::new();
    let mut comments = Vec::new();
    let mut left_out = Vec::new();
    for finding in result.findings.iter().filter(|f| !dismissed.contains(&f.key())) {
        if snapshot.said(finding, &result.summary) {
            left_out.push(finding.clone());
            continue;
        }
        let shown = finding.line.is_some_and(|l| snapshot.lines.get(&finding.path).is_some_and(|lines| lines.contains(&l)));
        match (shown, finding.line) {
            (true, Some(line)) => {
                let mut body = finding.comment.clone();
                if let Some(suggestion) = &finding.suggestion {
                    body.push_str(&format!("\n\n```suggestion\n{suggestion}\n```"));
                }
                comments.push((finding.path.clone(), line, body));
            }
            _ => general.push(match finding.line {
                Some(line) => format!("- `{}:{line}`: {}", finding.path, finding.comment),
                None => format!("- `{}`: {}", finding.path, finding.comment),
            }),
        }
    }
    // The merge risk first, then the summary: an earlier review of ours is
    // known by its body holding the summary (`ours`). Findings in the body
    // are read back line by line ("- `path:line`: ..."), so the risk's lines
    // never start that way.
    let mut body = String::new();
    // After an earlier review posted a merge risk, only what's changed.
    let previous = snapshot.reviews.iter().rev().map(|r| r.3.as_str()).find(|body| body.contains("**Merge risk"));
    if let Some(risk) = risk.and_then(|r| match previous {
        Some(previous) => r.markdown_since(previous),
        None => r.markdown(),
    }) {
        body.push_str(&risk);
        body.push_str("\n\n---\n\n");
    }
    body.push_str(result.summary.trim());
    if !general.is_empty() {
        body.push_str("\n\n");
        body.push_str(&general.join("\n"));
    }
    Draft { body, comments, left_out }
}

/// The event the verdict suggests; Comment on your own PR.
pub fn default_event(result: &ReviewResult, own: bool) -> &'static str {
    if own {
        return "COMMENT";
    }
    match result.verdict.as_deref() {
        Some("approve") => "APPROVE",
        Some("request_changes") => "REQUEST_CHANGES",
        _ => "COMMENT",
    }
}

/// Posts the review. Called only from the confirmation the person clicks;
/// it refuses anything but Comment on their own PR, and a review they've
/// already posted.
pub fn post(token: &str, repo: &str, number: i64, event: &str, draft: &Draft, snapshot: &Snapshot) -> Result<String, String> {
    if snapshot.is_own() && event != "COMMENT" {
        return Err("It's your own pull request, so GitHub only takes a comment.".into());
    }
    let repeated = snapshot.reviews.iter().any(|(login, state, commit, body)| {
        login.eq_ignore_ascii_case(&snapshot.viewer)
            && commit == &snapshot.head_sha
            && body.trim() == draft.body.trim()
            && matches!((state.as_str(), event), ("APPROVED", "APPROVE") | ("CHANGES_REQUESTED", "REQUEST_CHANGES") | ("COMMENTED", "COMMENT"))
    });
    if repeated {
        return Err("You've already posted this review to GitHub, so it wasn't sent again.".into());
    }
    let comments: Vec<Value> = draft.comments.iter().map(|(path, line, body)| json!({ "path": path, "line": line, "side": "RIGHT", "body": body })).collect();
    let payload = json!({ "commit_id": snapshot.head_sha, "event": event, "body": draft.body, "comments": comments });
    let posted = rest(token, "POST", &format!("repos/{repo}/pulls/{number}/reviews"), Some(&payload)).map_err(|e| format!("GitHub didn't take it: {e}"))?;
    Ok(posted["html_url"].as_str().unwrap_or_default().to_string())
}

/// Resolves the threads the review says are dealt with, once it's posted,
/// as Gannin's `resolvableThreads`: only unresolved review threads on this
/// PR that the viewer started, whatever IDs claude gave. A write: each is
/// tried once. The note to show, if any.
pub fn resolve_threads(token: &str, snapshot: &Snapshot, ids: &[String]) -> Option<String> {
    if ids.is_empty() || snapshot.node_id.is_empty() {
        return None;
    }
    let ids: Vec<&String> = ids.iter().collect::<HashSet<_>>().into_iter().collect();
    let query = "query($ids: [ID!]!) { nodes(ids: $ids) { ... on PullRequestReviewThread { id isResolved pullRequest { id } comments(first: 1) { nodes { author { login } } } } } }";
    let data = match crate::github::graphql(token, query, json!({ "ids": ids })) {
        Ok(data) => data,
        Err(error) => return Some(format!("Couldn't look up the threads to resolve: {error}")),
    };
    let threads: Vec<String> = data["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .filter(|n| n["isResolved"] == false && n["pullRequest"]["id"].as_str() == Some(snapshot.node_id.as_str()))
                .filter(|n| n["comments"]["nodes"][0]["author"]["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(&snapshot.viewer)))
                .filter_map(|n| n["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mutation = "mutation($thread: ID!) { resolveReviewThread(input: { threadId: $thread }) { thread { id } } }";
    let resolved = threads.iter().filter(|id| crate::github::mutate(token, mutation, json!({ "thread": id }), "resolveReviewThread").is_ok()).count();
    let failed = threads.len() - resolved;
    let mut notes = Vec::new();
    if resolved > 0 {
        notes.push(format!("Resolved {resolved} thread{} now dealt with", if resolved == 1 { "" } else { "s" }));
    }
    if failed > 0 {
        notes.push(format!("GitHub didn't resolve {failed} thread{} claude says {} dealt with; resolve {} on GitHub", if failed == 1 { "" } else { "s" }, if failed == 1 { "is" } else { "are" }, if failed == 1 { "it" } else { "them" }));
    }
    (!notes.is_empty()).then(|| notes.join(". "))
}

/// Who opened a PR: login, name (when they've given one) and avatar.
#[derive(Clone, Debug, PartialEq)]
pub struct Author {
    pub login: String,
    pub name: Option<String>,
    pub avatar: Option<String>,
}

/// What the review panel reads about its PR once: who opened it, and the
/// issues it closes as `(repo, number)`, for the plans linked to it.
pub fn pr_facts(token: &str, repo: &str, number: i64) -> Result<(Option<Author>, Vec<(String, i64)>), String> {
    let (owner, name) = repo.split_once('/').ok_or("Not a repository")?;
    let query = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { author { login avatarUrl ... on User { name } } closingIssuesReferences(first: 20) { nodes { number repository { nameWithOwner } } } } } }";
    let data = crate::github::graphql(token, query, json!({ "owner": owner, "name": name, "number": number })).map_err(|e| e.to_string())?;
    let pr = &data["repository"]["pullRequest"];
    let text = |v: &Value| v.as_str().map(str::to_string).filter(|s| !s.is_empty());
    let author = text(&pr["author"]["login"]).map(|login| Author { login, name: text(&pr["author"]["name"]), avatar: text(&pr["author"]["avatarUrl"]) });
    let closing = pr["closingIssuesReferences"]["nodes"]
        .as_array()
        .map(|nodes| nodes.iter().filter_map(|n| Some((n["repository"]["nameWithOwner"].as_str()?.to_string(), n["number"].as_i64()?))).collect())
        .unwrap_or_default();
    Ok((author, closing))
}

// MARK: - Changes since the review

/// What's happened on the PR since the review, as Check for Changes finds.
#[derive(Clone, Debug, PartialEq)]
pub struct Changes {
    /// OPEN, MERGED or CLOSED.
    pub state: String,
    pub new_commits: usize,
    /// The PR's head commit now.
    pub head: String,
    /// Comments and reviews by others since the review.
    pub new_comments: usize,
    /// The viewer's own latest review since the review: its state, when and where.
    pub mine: Option<(String, chrono::DateTime<chrono::Utc>, String)>,
    /// True when the viewer is currently listed in the PR's active review requests.
    pub re_requested: bool,
    /// True when the PR is currently in draft state.
    pub draft: bool,
}

impl Changes {
    pub fn summary(&self) -> String {
        match self.state.as_str() {
            "MERGED" => return "Merged".into(),
            "CLOSED" => return "Closed".into(),
            _ => {}
        }
        let mut parts = Vec::new();
        if self.new_commits > 0 {
            parts.push(format!("{} new commit{}", self.new_commits, if self.new_commits == 1 { "" } else { "s" }));
        }
        if self.new_comments > 0 {
            parts.push(format!("{} new comment{}", self.new_comments, if self.new_comments == 1 { "" } else { "s" }));
        }
        if parts.is_empty() { "No changes".into() } else { parts.join(", ") }
    }
}

/// Reads the PR's state, commits, comments and reviews, and counts what's
/// newer than `since` (the review). Read only.
/// `reviewed` is the head commit the review read, when known: commits are
/// counted after it, which holds when a push carries older commits (their
/// dates are when they were made). A head no longer in the list (a
/// force-push) counts as at least one new commit.
pub fn check(token: &str, repo: &str, number: i64, since: Option<chrono::DateTime<chrono::Utc>>, reviewed: Option<&str>) -> Result<Changes, String> {
    let (owner, name) = repo.split_once('/').ok_or("Not a repository")?;
    let query = "query($owner: String!, $name: String!, $number: Int!) { viewer { login } repository(owner: $owner, name: $name) { pullRequest(number: $number) { state isDraft headRefOid reviewRequests(first: 30) { nodes { requestedReviewer { ... on User { login } } } } commits(last: 100) { nodes { commit { oid committedDate } } } comments(last: 100) { nodes { createdAt author { login } } } reviews(last: 50) { nodes { state submittedAt url author { login } } } } } }";
    let data = crate::github::graphql(token, query, json!({ "owner": owner, "name": name, "number": number })).map_err(|e| e.to_string())?;
    let viewer = data["viewer"]["login"].as_str().unwrap_or("");
    let pr = &data["repository"]["pullRequest"];
    let after = |v: &Value| v.as_str().and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()).is_some_and(|t| since.is_none_or(|s| t > s));
    let nodes = |v: &Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let commits = nodes(&pr["commits"]);
    let head = pr["headRefOid"].as_str().unwrap_or_default().to_string();
    let new_commits = commits_after(&commits, &head, reviewed, &after);
    let others = |n: &Value| n["author"]["login"].as_str().is_some_and(|l| l != viewer);
    let reviews = nodes(&pr["reviews"]);
    let new_comments = nodes(&pr["comments"]).iter().filter(|c| others(c) && after(&c["createdAt"])).count()
        + reviews.iter().filter(|r| others(r) && after(&r["submittedAt"])).count();
    let mine = reviews
        .iter()
        .filter(|r| r["author"]["login"].as_str() == Some(viewer) && after(&r["submittedAt"]))
        .filter_map(|r| Some((r["state"].as_str()?.to_string(), r["submittedAt"].as_str()?.parse().ok()?, r["url"].as_str().unwrap_or_default().to_string())))
        .max_by_key(|r| r.1);
    let re_requested = !viewer.is_empty()
        && nodes(&pr["reviewRequests"])
            .iter()
            .any(|n| n["requestedReviewer"]["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(viewer)));
    let draft = pr["isDraft"].as_bool().unwrap_or(false);
    Ok(Changes { state: pr["state"].as_str().unwrap_or("OPEN").to_string(), new_commits, head, new_comments, mine, re_requested, draft })
}

/// The review panel's once-a-minute watch: like `check`, but only the PR's
/// state, its commits, active review requests and the viewer's own reviews,
/// so it's one small query and leaves comments to Check for Changes.
/// `new_comments` is always 0. Read only.
pub fn check_commits(token: &str, repo: &str, number: i64, since: Option<chrono::DateTime<chrono::Utc>>, reviewed: Option<&str>) -> Result<Changes, String> {
    let (owner, name) = repo.split_once('/').ok_or("Not a repository")?;
    let query = "query($owner: String!, $name: String!, $number: Int!) { viewer { login } repository(owner: $owner, name: $name) { pullRequest(number: $number) { state isDraft headRefOid reviewRequests(first: 30) { nodes { requestedReviewer { ... on User { login } } } } commits(last: 100) { nodes { commit { oid committedDate } } } reviews(last: 50) { nodes { state submittedAt url author { login } } } } } }";
    let data = crate::github::graphql(token, query, json!({ "owner": owner, "name": name, "number": number })).map_err(|e| e.to_string())?;
    let viewer = data["viewer"]["login"].as_str().unwrap_or("");
    let pr = &data["repository"]["pullRequest"];
    let after = |v: &Value| v.as_str().and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()).is_some_and(|t| since.is_none_or(|s| t > s));
    let nodes = |v: &Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let commits = nodes(&pr["commits"]);
    let head = pr["headRefOid"].as_str().unwrap_or_default().to_string();
    let new_commits = commits_after(&commits, &head, reviewed, &after);
    let mine = nodes(&pr["reviews"])
        .iter()
        .filter(|r| r["author"]["login"].as_str() == Some(viewer) && after(&r["submittedAt"]))
        .filter_map(|r| Some((r["state"].as_str()?.to_string(), r["submittedAt"].as_str()?.parse().ok()?, r["url"].as_str().unwrap_or_default().to_string())))
        .max_by_key(|r| r.1);
    let re_requested = !viewer.is_empty()
        && nodes(&pr["reviewRequests"])
            .iter()
            .any(|n| n["requestedReviewer"]["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(viewer)));
    let draft = pr["isDraft"].as_bool().unwrap_or(false);
    Ok(Changes { state: pr["state"].as_str().unwrap_or("OPEN").to_string(), new_commits, head, new_comments: 0, mine, re_requested, draft })
}

/// The commits after the one the review read (`reviewed`), or, when that
/// isn't known, those dated after the review. A reviewed head no longer
/// in the list (a force-push) counts as at least one.
fn commits_after(commits: &[Value], head: &str, reviewed: Option<&str>, after: &dyn Fn(&Value) -> bool) -> usize {
    let by_time = commits.iter().filter(|c| after(&c["commit"]["committedDate"])).count();
    match reviewed {
        Some(sha) if sha == head => 0,
        Some(sha) => match commits.iter().position(|c| c["commit"]["oid"].as_str() == Some(sha)) {
            Some(i) => commits.len() - i - 1,
            None => by_time.max(1),
        },
        None => by_time,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commits(oids: &[(&str, &str)]) -> Vec<Value> {
        oids.iter().map(|(oid, at)| json!({ "commit": { "oid": oid, "committedDate": at } })).collect()
    }

    fn finding(comment: &str) -> Finding {
        Finding { path: "a.rs".into(), line: Some(3), comment: comment.into(), severity: None, category: None, suggestion: None }
    }

    fn result(summary: &str, verdict: Option<&str>, findings: Vec<Finding>) -> ReviewResult {
        ReviewResult { summary: summary.into(), verdict: verdict.map(Into::into), findings, ..Default::default() }
    }

    fn time(s: &str) -> chrono::DateTime<chrono::Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn a_rerun_differing_only_in_what_gannin_shows_posts_the_same() {
        let first = result("Fine", Some("comment"), vec![finding("one")]);
        let mut other = result("Fine", Some("comment"), vec![finding("one")]);
        other.headline = Some("Another headline".into());
        other.flow = vec!["step".into()];
        other.resolved = vec!["thread".into()];
        assert!(first.posts_same(&other));
    }

    #[test]
    fn a_changed_summary_or_verdict_posts_something_new() {
        let first = result("Fine", Some("comment"), vec![finding("one")]);
        assert!(!first.posts_same(&result("Issues", Some("comment"), vec![finding("one")])));
        assert!(!first.posts_same(&result("Fine", Some("approve"), vec![finding("one")])));
        assert!(!first.posts_same(&result("Fine", None, vec![finding("one")])));
    }

    #[test]
    fn findings_are_compared_as_a_set_in_every_field() {
        let (one, two) = (finding("one"), finding("two"));
        let first = result("Fine", None, vec![one.clone(), two.clone()]);
        assert!(first.posts_same(&result("Fine", None, vec![two.clone(), one.clone()])));
        assert!(!first.posts_same(&result("Fine", None, vec![one.clone()])));
        assert!(!result("Fine", None, vec![one.clone()]).posts_same(&first));
        let mut graver = one.clone();
        graver.severity = Some("blocker".into());
        assert!(!result("Fine", None, vec![one.clone()]).posts_same(&result("Fine", None, vec![graver])));
        let mut suggested = one.clone();
        suggested.suggestion = Some("let x = 1;".into());
        assert!(!result("Fine", None, vec![one]).posts_same(&result("Fine", None, vec![suggested])));
    }

    #[test]
    fn content_since_is_kept_for_a_result_that_posts_the_same() {
        let mut first = result("Fine", None, vec![finding("one")]);
        first.at = Some(time("2026-11-01T00:00:00Z"));
        let mut again = first.clone();
        again.at = Some(time("2026-11-02T00:00:00Z"));
        let mut changed = result("Fine", None, vec![finding("two")]);
        changed.at = Some(time("2026-11-03T00:00:00Z"));
        // The first result: its own time.
        assert_eq!(content_since(None, None, &first), first.at);
        // The same again: still the first's.
        assert_eq!(content_since(Some(&first), first.at, &again), first.at);
        // Something new: its own time.
        assert_eq!(content_since(Some(&again), first.at, &changed), changed.at);
        // Nothing carried over yet (a panel opened with a result read): the
        // previous result's time, not the new one's.
        assert_eq!(content_since(Some(&first), None, &again), first.at);
    }

    fn after(since: &str) -> impl Fn(&Value) -> bool {
        let since: chrono::DateTime<chrono::Utc> = since.parse().unwrap();
        move |v: &Value| v.as_str().and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()).is_some_and(|t| t > since)
    }

    #[test]
    fn counts_commits_after_the_reviewed_head() {
        let list = commits(&[("a", "2026-11-01T00:00:00Z"), ("b", "2026-11-02T00:00:00Z"), ("c", "2026-11-03T00:00:00Z")]);
        let after = after("2026-11-01T12:00:00Z");
        assert_eq!(commits_after(&list, "c", Some("c"), &after), 0);
        assert_eq!(commits_after(&list, "c", Some("a"), &after), 2);
        // A force-push: the reviewed head's gone, at least one.
        assert_eq!(commits_after(&list, "c", Some("gone"), &after), 2);
        assert_eq!(commits_after(&commits(&[("x", "2026-10-01T00:00:00Z")]), "x", Some("gone"), &after), 1);
        // No reviewed head known: by date.
        assert_eq!(commits_after(&list, "c", None, &after), 2);
    }

    #[test]
    fn parses_fenced_and_unfenced_review_json() {
        let bare = r#"Here is the review:

    {
      "headline": "Tidy bump",
      "summary": "Looks good.",
      "verdict": "approve",
      "effort": 2,
      "findings": []
    }"#;
        let r1 = parse(bare).expect("bare/indented JSON should parse");
        assert_eq!(r1.summary, "Looks good.");
        assert_eq!(r1.verdict.as_deref(), Some("approve"));

        let untagged = "Done\n```\n{\"summary\":\"Also fine\",\"findings\":[]}\n```";
        let r2 = parse(untagged).expect("untagged code fence should parse");
        assert_eq!(r2.summary, "Also fine");
    }
}
