//! Review Stack: a PR and the PRs it hangs together with, reviewed one at a
//! time with what's needed first going first.
//!
//! From the PR it's pointed at, the stack is walked both ways: up through
//! what it needs (stacked branches and written links, as `pr_deps` reads
//! them), and down through what needs it (PRs stacked on its branch, and
//! PRs whose description names it). Up stays up and down stays down, so
//! siblings branching off an ancestor are left out. Merged and closed PRs
//! show but aren't walked past. The person
//! confirms the tree, unticking any to leave out, and each review is then
//! briefed with the stack and the findings already raised above it.

use crate::charts::Theme;
use crate::pr_deps::{self, Key};
use crate::review::ReviewResult;
use gpui::{div, prelude::*, px, ClickEvent, Context, EventEmitter, FontWeight, KeyDownEvent, SharedString, Window};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// The most PRs one walk fetches, so a busy org can't run it away.
const MOST: usize = 25;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
}

impl State {
    fn reviewable(self) -> bool {
        matches!(self, State::Open | State::Draft)
    }

    fn label(self) -> &'static str {
        match self {
            State::Open => "Open",
            State::Draft => "Draft",
            State::Merged => "Merged",
            State::Closed => "Closed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StackPr {
    pub key: Key,
    pub id: String,
    pub title: String,
    pub url: String,
    pub state: State,
    pub base: String,
    pub head: String,
    pub needs: Vec<Key>,
}

impl StackPr {
    pub fn short(&self) -> String {
        short(&self.key)
    }

    pub fn subject(&self) -> crate::launch::Subject {
        crate::launch::Subject { id: self.id.clone(), repo: self.key.0.clone(), number: self.key.1, title: self.title.clone(), url: self.url.clone() }
    }
}

fn short(key: &Key) -> String {
    format!("{}#{}", key.0.rsplit('/').next().unwrap_or(&key.0), key.1)
}

/// A query string's value, percent-encoded.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn from_json(v: &Value, repo: &str) -> Option<StackPr> {
    let number = v["number"].as_i64()?;
    let state = if v["merged_at"].is_string() {
        State::Merged
    } else if v["state"] == "closed" {
        State::Closed
    } else if v["draft"] == true {
        State::Draft
    } else {
        State::Open
    };
    let repo = v["base"]["repo"]["full_name"].as_str().unwrap_or(repo).to_string();
    let body = v["body"].as_str().unwrap_or("");
    Some(StackPr {
        needs: pr_deps::needs(body, &repo),
        key: (repo, number),
        id: v["node_id"].as_str().unwrap_or("").to_string(),
        title: v["title"].as_str().unwrap_or("").to_string(),
        url: v["html_url"].as_str().unwrap_or("").to_string(),
        state,
        base: v["base"]["ref"].as_str().unwrap_or("").to_string(),
        head: v["head"]["ref"].as_str().unwrap_or("").to_string(),
    })
}

fn fetch(token: &str, key: &Key) -> Option<StackPr> {
    let v = crate::github::rest_get(token, &format!("repos/{}/pulls/{}", key.0, key.1)).ok()?;
    from_json(&v, &key.0)
}

/// The PRs a list endpoint gives, as stack PRs.
fn list(token: &str, path: &str, repo: &str) -> Vec<StackPr> {
    crate::github::rest_get(token, path).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|v| from_json(v, repo)).collect()
}

/// Open PRs whose description may name `key`, from GitHub's search: only
/// candidates, kept once their own description is read and does name it.
fn naming(token: &str, key: &Key) -> Vec<Key> {
    let (owner, name) = key.0.split_once('/').unwrap_or((&key.0, &key.0));
    let query = format!("\"{name}#{}\" org:{owner} is:pr is:open", key.1);
    let Ok(found) = crate::github::rest_get(token, &format!("search/issues?per_page=20&q={}", encode(&query))) else { return Vec::new() };
    found["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let url = item["pull_request"]["html_url"].as_str().or(item["html_url"].as_str())?;
            let path = url.strip_prefix("https://github.com/")?;
            let parts: Vec<&str> = path.split('/').collect();
            Some((format!("{}/{}", parts.first()?, parts.get(1)?), parts.get(3)?.parse().ok()?))
        })
        .collect()
}

/// Which way a PR was reached, and so which way it's walked on.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Both,
    Up,
    Down,
}

/// The stack around `start`. Runs off the main thread: it's many calls.
pub fn walk(token: &str, start: &Key) -> Result<Vec<StackPr>, String> {
    let first = fetch(token, start).ok_or_else(|| format!("Couldn't read {} from GitHub.", short(start)))?;
    let mut found: Vec<StackPr> = Vec::new();
    // (PR, who brought it in, way): a search hit is only kept when it names that one.
    let mut queue: VecDeque<(StackPr, Option<Key>, Way)> = VecDeque::from([(first, None, Way::Both)]);
    let known = |found: &[StackPr], key: &Key| found.iter().any(|p| pr_deps::same(&p.key, key));
    while let Some((pr, named, way)) = queue.pop_front() {
        if found.len() >= MOST || known(&found, &pr.key) {
            continue;
        }
        if named.as_ref().is_some_and(|k| !pr.needs.iter().any(|n| pr_deps::same(n, k))) {
            continue;
        }
        found.push(pr.clone());
        if !pr.state.reviewable() {
            continue;
        }
        let (owner, _) = pr.key.0.split_once('/').unwrap_or((&pr.key.0, ""));
        let mut next: Vec<(StackPr, Option<Key>, Way)> = Vec::new();
        // What it needs: its written links, and the PR whose branch it's on.
        // Below the start, what's needed is already above, or it's a sibling's.
        if way != Way::Down {
            for key in &pr.needs {
                if !known(&found, key) {
                    next.extend(fetch(token, key).map(|p| (p, None, Way::Up)));
                }
            }
            if !pr.base.is_empty() {
                let under = list(token, &format!("repos/{}/pulls?state=all&per_page=5&head={}", pr.key.0, encode(&format!("{owner}:{}", pr.base))), &pr.key.0);
                next.extend(under.into_iter().next().map(|p| (p, None, Way::Up)));
            }
        }
        // What needs it: PRs on its branch, and PRs whose description names it.
        if way != Way::Up {
            if !pr.head.is_empty() {
                next.extend(list(token, &format!("repos/{}/pulls?state=open&per_page=20&base={}", pr.key.0, encode(&pr.head)), &pr.key.0).into_iter().map(|p| (p, None, Way::Down)));
            }
            for key in naming(token, &pr.key) {
                if !known(&found, &key) && !next.iter().any(|(p, _, _)| pr_deps::same(&p.key, &key)) {
                    next.extend(fetch(token, &key).map(|p| (p, Some(pr.key.clone()), Way::Down)));
                }
            }
        }
        queue.extend(next);
    }
    Ok(found)
}

/// What each PR needs, among the stack and beyond it.
pub fn graph(prs: &[StackPr]) -> HashMap<Key, Vec<Key>> {
    let nodes: Vec<pr_deps::Node> = prs.iter().map(|p| pr_deps::Node { key: p.key.clone(), base: p.base.clone(), head: p.head.clone(), needs: p.needs.clone() }).collect();
    pr_deps::graph(&nodes)
}

/// The stack in review order, what's needed first on top, with each one's
/// depth in the tree.
pub fn ordered(prs: &[StackPr]) -> Vec<(usize, usize)> {
    let keys: Vec<Key> = prs.iter().map(|p| p.key.clone()).collect();
    pr_deps::order(&keys, &graph(prs))
}

/// Why `pr` needs each of what it needs: "stacked on" when its branch is
/// on that one's, else "linked".
fn why(pr: &StackPr, need: &Key, prs: &[StackPr]) -> &'static str {
    let stacked = prs.iter().any(|o| pr_deps::same(&o.key, need) && o.key.0.eq_ignore_ascii_case(&pr.key.0) && !o.head.is_empty() && o.head == pr.base);
    if stacked {
        "stacked on"
    } else {
        "linked to"
    }
}

/// The Stack section of one review's brief: the whole stack in order, where
/// this one sits, and what the reviews before it raised.
pub fn context(stack: &[StackPr], at: usize, done: &[(StackPr, ReviewResult)]) -> String {
    let deps = graph(stack);
    let mut out = format!(
        "\n## Stack\n\nThis PR is one of {} reviewed in order, each after what it needs. Review only this PR's own change: its diff against its base leaves out the PRs its branch is stacked on, and PRs it needs in other repos are reviewed on their own. Use what's below to judge whether it builds correctly on them, and don't raise again what an earlier review in this stack already raised; do say when this PR fixes, depends on or makes worse one of those.\n\n",
        stack.len()
    );
    for (i, pr) in stack.iter().enumerate() {
        let needs: Vec<String> = deps.get(&pr.key).into_iter().flatten().map(|k| format!("{} {}", why(pr, k, stack), short(k))).collect();
        out.push_str(&format!(
            "{}. {} {} ({}){}{}\n",
            i + 1,
            pr.short(),
            pr.title,
            pr.state.label(),
            if needs.is_empty() { String::new() } else { format!(", {}", needs.join(", ")) },
            if i == at { ": **this one**" } else { "" }
        ));
    }
    if !done.is_empty() {
        out.push_str("\n### Raised by the reviews before this one\n");
        for (pr, result) in done {
            out.push_str(&format!("\n**{}**: {}{}\n", pr.short(), result.verdict.as_deref().unwrap_or("no verdict"), result.headline.as_deref().map(|h| format!(", {h}")).unwrap_or_default()));
            if result.findings.is_empty() {
                out.push_str("- No findings.\n");
            }
            for f in result.findings.iter().take(20) {
                let comment: String = f.comment.chars().take(240).collect();
                out.push_str(&format!("- `{}{}` [{}] {}\n", f.path, f.line.map(|l| format!(":{l}")).unwrap_or_default(), f.severity.as_deref().unwrap_or("minor"), comment.replace('\n', " ")));
            }
        }
    }
    out
}

/// The confirm sheet's answer: the PRs to review, in order, or nothing.
pub enum StackEvent {
    Start(Vec<StackPr>),
    Cancel,
}

impl EventEmitter<StackEvent> for ReviewStackSheet {}

pub struct ReviewStackSheet {
    start: Key,
    /// None while it's walked; then the stack, or why it couldn't be.
    stack: Option<Result<Vec<StackPr>, String>>,
    ticked: Vec<bool>,
    focus: gpui::FocusHandle,
}

impl ReviewStackSheet {
    pub fn new(start: Key, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let from = start.clone();
        cx.spawn(async move |this, cx| {
            let walked = cx
                .background_executor()
                .spawn(async move {
                    let token = crate::auth::token().ok_or_else(|| "Not signed in to GitHub.".to_string())?;
                    walk(&token, &from)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Ok(prs) = &walked {
                    // In review order from here on.
                    let order = ordered(prs);
                    let sorted: Vec<StackPr> = order.iter().map(|(i, _)| prs[*i].clone()).collect();
                    this.ticked = sorted.iter().map(|p| p.state.reviewable()).collect();
                    this.stack = Some(Ok(sorted));
                } else {
                    this.stack = Some(walked);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self { start, stack: None, ticked: Vec::new(), focus }
    }

    fn chip(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool, enabled: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(gpui::ElementId::Name(id.into()))
            .flex_none()
            .px_2()
            .py_0p5()
            .rounded_md()
            .text_sm()
            .border_1()
            .border_color(if on { theme.selected } else { theme.border })
            .when(on, |d| d.bg(theme.selected.opacity(0.15)).text_color(theme.selected))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(theme.row_selected)))
            .when(!enabled, |d| d.opacity(0.5))
            .child(label.into())
    }

    fn picked(&self) -> Vec<StackPr> {
        match &self.stack {
            Some(Ok(prs)) => prs.iter().zip(&self.ticked).filter(|(_, t)| **t).map(|(p, _)| p.clone()).collect(),
            _ => Vec::new(),
        }
    }
}

impl Render for ReviewStackSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let body: gpui::AnyElement = match &self.stack {
            None => div().p_4().text_sm().text_color(theme.secondary).child(format!("Finding what {} needs and what needs it…", short(&self.start))).into_any_element(),
            Some(Err(e)) => div().p_4().text_sm().text_color(theme.critical()).child(e.clone()).into_any_element(),
            Some(Ok(prs)) => {
                let depth: HashMap<usize, usize> = ordered(prs).into_iter().collect();
                let deps = graph(prs);
                let rows = prs.iter().enumerate().map(|(i, pr)| {
                    let on = self.ticked.get(i).copied().unwrap_or(false);
                    let can = pr.state.reviewable();
                    let d = depth.get(&i).copied().unwrap_or(0);
                    let tint = match pr.state {
                        State::Open => theme.good(),
                        State::Draft => theme.secondary,
                        State::Merged => theme.slot(6),
                        State::Closed => theme.critical(),
                    };
                    let reasons: Vec<String> = deps.get(&pr.key).into_iter().flatten().map(|k| {
                        let listed = prs.iter().any(|p| pr_deps::same(&p.key, k));
                        format!("{} {}{}", why(pr, k, prs), short(k), if listed { "" } else { " (not found)" })
                    }).collect();
                    let is_start = pr_deps::same(&pr.key, &self.start);
                    div()
                        .id(SharedString::from(format!("stack-row-{i}")))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .py_1()
                        .pl(px(12. + d as f32 * 18.))
                        .pr_3()
                        .text_sm()
                        .when(can, |r| {
                            r.cursor_pointer().hover(|s| s.bg(theme.row_selected)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(t) = this.ticked.get_mut(i) {
                                    *t = !*t;
                                }
                                cx.notify();
                            }))
                        })
                        .child(
                            div()
                                .mt_0p5()
                                .flex_none()
                                .size(px(13.))
                                .rounded(px(3.))
                                .border_1()
                                .border_color(if on { theme.selected } else { theme.secondary })
                                .when(on, |b| b.bg(theme.selected))
                                .when(!can, |b| b.opacity(0.3))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(theme.on_selected)
                                .child(if on { "✓" } else { "" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(div().flex_none().px_1p5().rounded_sm().text_xs().border_1().border_color(tint).text_color(tint).child(pr.state.label()))
                                        .child(div().flex_none().text_color(theme.secondary).child(pr.short()))
                                        .child(div().flex_1().min_w_0().truncate().when(!can, |t| t.text_color(theme.secondary)).child(pr.title.clone()))
                                        .when(is_start, |r| r.child(div().flex_none().text_xs().text_color(theme.tertiary).child("picked"))),
                                )
                                .when(!reasons.is_empty(), |c| c.child(div().text_xs().text_color(theme.tertiary).child(reasons.join(" · ")))),
                        )
                });
                div().id("stack-rows").flex_1().min_h_0().overflow_y_scroll().py_2().children(rows).into_any_element()
            }
        };
        let count = self.picked().len();
        let ready = count > 0;
        div()
            .id("review-stack-sheet")
            .track_focus(&self.focus)
            .occlude()
            .w(px(720.))
            .max_h(px(620.))
            .flex()
            .flex_col()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded_xl()
            .shadow_lg()
            .overflow_hidden()
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(StackEvent::Cancel);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Review the stack around {}", short(&self.start))))
                    .child(div().text_sm().text_color(theme.secondary).child("Each is reviewed in its own tab, in this order, once the one before has its review. Each review is told the stack and what the ones before it raised. Untick any to leave out; merged and closed ones are shown for context.")),
            )
            .child(body)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1())
                    .child(Self::chip("stack-cancel", "Cancel", false, true, &theme).on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(StackEvent::Cancel))))
                    .child(
                        Self::chip("stack-start", if count == 1 { "Review 1".to_string() } else { format!("Review {count} in Order") }, true, ready, &theme).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let picked = this.picked();
                            if !picked.is_empty() {
                                cx.emit(StackEvent::Start(picked));
                            }
                        })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(repo: &str, n: i64, base: &str, head: &str, needs: &[(&str, i64)]) -> StackPr {
        StackPr {
            key: (repo.into(), n),
            id: String::new(),
            title: format!("PR {n}"),
            url: String::new(),
            state: State::Open,
            base: base.into(),
            head: head.into(),
            needs: needs.iter().map(|(r, n)| (r.to_string(), *n)).collect(),
        }
    }

    #[test]
    fn stacked_and_linked_order_bottom_up() {
        let prs = vec![
            pr("o/k8s", 9, "main", "k", &[("o/mono", 2)]),
            pr("o/mono", 2, "a", "b", &[]),
            pr("o/mono", 1, "main", "a", &[]),
        ];
        let order: Vec<i64> = ordered(&prs).iter().map(|(i, _)| prs[*i].key.1).collect();
        assert_eq!(order, vec![1, 2, 9]);
        assert_eq!(why(&prs[1], &prs[2].key, &prs), "stacked on");
        assert_eq!(why(&prs[0], &prs[1].key, &prs), "linked to");
    }

    #[test]
    fn context_marks_this_one_and_carries_findings() {
        let prs = vec![pr("o/mono", 1, "main", "a", &[]), pr("o/mono", 2, "a", "b", &[])];
        let done = ReviewResult { verdict: Some("comment".into()), findings: vec![crate::review::Finding { path: "x.rs".into(), line: Some(3), comment: "Off by one".into(), severity: Some("major".into()), category: None, suggestion: None }], ..Default::default() };
        let text = context(&prs, 1, &[(prs[0].clone(), done)]);
        assert!(text.contains("2. mono#2 PR 2 (Open), stacked on mono#1: **this one**"));
        assert!(text.contains("`x.rs:3` [major] Off by one"));
    }

    #[test]
    fn encodes_a_search() {
        assert_eq!(encode("\"mono#1\" is:pr"), "%22mono%231%22%20is%3Apr");
    }
}
