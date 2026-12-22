//! Persistent Factory Blueprint execution engine, interactive session binder,
//! PR lifecycle watcher, automatic event triggers, semantic Foreman router, and
//! observability metrics aggregator.
//!
//! Each run lives in `~/.gannin/blueprints/runs/<run-id>/run.json` with stage
//! artifacts beside it in `artifacts/`, so runs survive app restarts and Marra
//! can surface pending human gates across every org and remote server.

use crate::blueprints::{Blueprint, Stage, StageMode, Transition, TriggerKind, DONE_STAGE};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    #[default]
    Running,
    WaitingAtGate,
    WaitingOnSession,
    WaitingOnPr,
    Done,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label(self) -> &'static str {
        match self {
            RunStatus::Running => "Running",
            RunStatus::WaitingAtGate => "Waiting at gate",
            RunStatus::WaitingOnSession => "Waiting on session",
            RunStatus::WaitingOnPr => "Waiting on PR",
            RunStatus::Done => "Done",
            RunStatus::Failed => "Failed",
            RunStatus::Cancelled => "Cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, RunStatus::Done | RunStatus::Failed | RunStatus::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Pending,
    Running,
    WaitingAtGate,
    Done,
    Skipped,
    Failed,
}

impl TaskStatus {
    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Pending => "Pending",
            TaskStatus::Running => "In progress",
            TaskStatus::WaitingAtGate => "At gate",
            TaskStatus::Done => "Done",
            TaskStatus::Skipped => "Skipped",
            TaskStatus::Failed => "Failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTaskRun {
    pub index: usize,
    pub text: String,
    #[serde(default)]
    pub status: TaskStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunSource {
    Manual {
        request: String,
    },
    Plan {
        path: String,
        title: String,
        tasks: Vec<PlanTaskRun>,
        active_task: usize,
    },
    Issue {
        repo: String,
        number: i64,
        title: String,
        url: String,
    },
}

impl RunSource {
    pub fn title(&self) -> String {
        match self {
            RunSource::Manual { request } => {
                let first = request.lines().next().unwrap_or("Manual run").trim();
                if first.is_empty() { "Manual run".into() } else { first.chars().take(72).collect() }
            }
            RunSource::Plan { title, .. } => title.clone(),
            RunSource::Issue { repo, number, title, .. } => {
                let short = repo.rsplit('/').next().unwrap_or(repo);
                format!("{short}#{number} {title}")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingGate {
    pub stage_id: String,
    pub title: String,
    pub prompt: String,
    pub opened_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageExecution {
    pub stage_id: String,
    pub stage_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_index: Option<usize>,
    pub mode: StageMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub status: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_reason: Option<String>,
}

impl StageExecution {
    pub fn duration_secs(&self) -> i64 {
        self.finished_at
            .map(|end| (end - self.started_at).num_seconds().max(0))
            .unwrap_or(0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlueprintRun {
    pub id: String,
    pub blueprint: Blueprint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_repo: Option<String>,
    pub workdir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<crate::servers::Server>,
    pub source: RunSource,
    pub status: RunStatus,
    pub current_stage: String,
    #[serde(default)]
    pub visit_counts: BTreeMap<String, u32>,
    #[serde(default)]
    pub artifacts: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_gate: Option<PendingGate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_gate_decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit_code: Option<i32>,
    /// Linked live Gannin session (`Launch::id`) for `Interactive` stages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_launch_id: Option<String>,
    /// Prepared brief for launching a new interactive session on this stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_brief: Option<String>,
    /// Loop-back feedback waiting to be sent into the linked live session via `page.tell`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_session_message: Option<String>,
    /// Pull request URLs associated with this run (watched by `StageMode::Pr`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pr_urls: Vec<String>,
    #[serde(default)]
    pub history: Vec<StageExecution>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BlueprintRun {
    pub fn plan_progress(&self) -> Option<(usize, usize)> {
        if let RunSource::Plan { tasks, .. } = &self.source {
            let done = tasks.iter().filter(|t| matches!(t.status, TaskStatus::Done | TaskStatus::Skipped)).count();
            return Some((done, tasks.len()));
        }
        None
    }

    pub fn completed_plan_indices(&self) -> Vec<usize> {
        if let RunSource::Plan { tasks, .. } = &self.source {
            return tasks.iter().filter(|t| t.status == TaskStatus::Done).map(|t| t.index).collect();
        }
        Vec::new()
    }

    pub fn active_task_index(&self) -> Option<usize> {
        if let RunSource::Plan { tasks, active_task, .. } = &self.source {
            return (*active_task < tasks.len()).then_some(*active_task);
        }
        None
    }

    pub fn active_task_text(&self) -> Option<&str> {
        if let RunSource::Plan { tasks, active_task, .. } = &self.source {
            return tasks.get(*active_task).map(|t| t.text.as_str());
        }
        None
    }

    /// Collects PR URLs from explicit `pr_urls`, `artifacts["pr_url"]`, and any linked session launch.
    pub fn resolved_pr_urls(&self) -> Vec<String> {
        let mut urls = self.pr_urls.clone();
        if let Some(raw) = self.artifacts.get("pr_url") {
            for line in raw.lines().map(str::trim).filter(|l| l.starts_with("http")) {
                if !urls.iter().any(|u| u == line) {
                    urls.push(line.to_string());
                }
            }
        }
        if let Some(launch_id) = &self.session_launch_id {
            if let Some(launch) = crate::launch::saved().into_iter().find(|l| l.id == *launch_id) {
                for url in launch.pull_requests() {
                    if !urls.iter().any(|u| u == &url) {
                        urls.push(url);
                    }
                }
            }
        }
        urls
    }
}

fn runs_root() -> PathBuf {
    crate::paths::app_dir().join("blueprints/runs")
}

pub fn run_dir(id: &str) -> PathBuf {
    runs_root().join(id)
}

fn run_file(id: &str) -> PathBuf {
    run_dir(id).join("run.json")
}

fn triggered_file() -> PathBuf {
    crate::paths::app_dir().join("blueprints/triggered.json")
}

/// Persists a run atomically to disk.
pub fn save_run(run: &BlueprintRun) {
    let path = run_file(&run.id);
    let Ok(bytes) = serde_json::to_vec_pretty(run) else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn write_artifact(run_id: &str, name: &str, content: &str) {
    let dir = run_dir(run_id).join("artifacts");
    if std::fs::create_dir_all(&dir).is_ok() {
        let file = format!("{}.md", crate::blueprints::slugify(name));
        let _ = std::fs::write(dir.join(file), content);
    }
}

pub fn load_run(id: &str) -> Option<BlueprintRun> {
    std::fs::read(run_file(id)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// All saved blueprint runs, newest updated first.
pub fn list_runs() -> Vec<BlueprintRun> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(runs_root()).into_iter().flatten().flatten() {
        let path = entry.path().join("run.json");
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(run) = serde_json::from_slice::<BlueprintRun>(&bytes) {
                out.push(run);
            }
        }
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

/// Runs currently paused at a human gate (surfaced in Marra's Needs you queue).
pub fn pending_gates() -> Vec<BlueprintRun> {
    list_runs()
        .into_iter()
        .filter(|r| r.status == RunStatus::WaitingAtGate && r.pending_gate.is_some())
        .collect()
}

/// Binds a live Gannin session (`Launch::id`) to a blueprint run.
pub fn attach_session(run_id: &str, launch_id: String) -> Option<BlueprintRun> {
    let mut run = load_run(run_id)?;
    run.session_launch_id = Some(launch_id);
    run.updated_at = Utc::now();
    save_run(&run);
    Some(run)
}

/// Drains any pending loop-back feedback message waiting to be delivered to a live session.
pub fn take_pending_session_message(run_id: &str) -> Option<(String, String)> {
    let mut run = load_run(run_id)?;
    let launch_id = run.session_launch_id.clone()?;
    let msg = run.pending_session_message.take()?;
    run.updated_at = Utc::now();
    save_run(&run);
    Some((launch_id, msg))
}

/// Finds an active blueprint run currently bound to `launch_id`.
#[allow(dead_code)]
pub fn find_run_for_session(launch_id: &str) -> Option<BlueprintRun> {
    list_runs()
        .into_iter()
        .find(|r| !r.status.is_terminal() && r.session_launch_id.as_deref() == Some(launch_id))
}

fn new_run_base(
    blueprint: Blueprint,
    org: Option<String>,
    harness_repo: Option<String>,
    workdir: PathBuf,
    server: Option<crate::servers::Server>,
    source: RunSource,
    status: RunStatus,
    artifacts: BTreeMap<String, String>,
    pr_urls: Vec<String>,
) -> BlueprintRun {
    let now = Utc::now();
    let id = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    let entry = blueprint.entry.clone();
    BlueprintRun {
        id,
        blueprint,
        org,
        harness_repo,
        workdir,
        server,
        source,
        status,
        current_stage: entry,
        visit_counts: BTreeMap::new(),
        artifacts,
        pending_gate: None,
        last_gate_decision: None,
        last_exit_code: None,
        session_launch_id: None,
        session_brief: None,
        pending_session_message: None,
        pr_urls,
        history: Vec::new(),
        created_at: now,
        updated_at: now,
        error: None,
    }
}

/// Creates a new manual blueprint run and persists it.
pub fn start_manual(
    blueprint: Blueprint,
    request: String,
    org: Option<String>,
    harness_repo: Option<String>,
    workdir: PathBuf,
    server: Option<crate::servers::Server>,
) -> Result<BlueprintRun, String> {
    let errors = crate::blueprints::validate(&blueprint);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let mut artifacts = BTreeMap::new();
    artifacts.insert("request".into(), request.clone());
    let run = new_run_base(
        blueprint,
        org,
        harness_repo,
        workdir,
        server,
        RunSource::Manual { request },
        RunStatus::Running,
        artifacts,
        Vec::new(),
    );
    save_run(&run);
    Ok(run)
}

/// Creates a new Issue-driven blueprint run and persists it.
pub fn start_issue(
    blueprint: Blueprint,
    repo: String,
    number: i64,
    title: String,
    url: String,
    body: String,
    org: Option<String>,
    harness_repo: Option<String>,
    workdir: PathBuf,
    server: Option<crate::servers::Server>,
) -> Result<BlueprintRun, String> {
    let errors = crate::blueprints::validate(&blueprint);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let mut artifacts = BTreeMap::new();
    let request = format!("{repo}#{number}: {title}\nURL: {url}\n\n{body}");
    artifacts.insert("request".into(), request.clone());
    artifacts.insert("issue".into(), request);
    let run = new_run_base(
        blueprint,
        org,
        harness_repo,
        workdir,
        server,
        RunSource::Issue { repo, number, title, url },
        RunStatus::Running,
        artifacts,
        Vec::new(),
    );
    save_run(&run);
    Ok(run)
}

/// Creates a new Plan-driven blueprint run from a harness Plan document's checklist.
pub fn start_plan(
    blueprint: Blueprint,
    plan_path: String,
    plan_title: String,
    plan_markdown: String,
    org: Option<String>,
    harness_repo: Option<String>,
    workdir: PathBuf,
    server: Option<crate::servers::Server>,
) -> Result<BlueprintRun, String> {
    let errors = crate::blueprints::validate(&blueprint);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let parsed = crate::blueprints::extract_plan_tasks(&plan_markdown);
    if parsed.is_empty() {
        return Err("This plan has no checklist items (`- [ ] ...`) to execute.".into());
    }
    let mut tasks: Vec<PlanTaskRun> = parsed
        .into_iter()
        .map(|t| PlanTaskRun {
            index: t.index,
            text: t.text,
            status: if t.done { TaskStatus::Done } else { TaskStatus::Pending },
        })
        .collect();
    let active_task = tasks.iter().position(|t| t.status == TaskStatus::Pending).unwrap_or(tasks.len());
    let status = if active_task < tasks.len() {
        tasks[active_task].status = TaskStatus::Running;
        RunStatus::Running
    } else {
        RunStatus::Done
    };
    let mut artifacts = BTreeMap::new();
    artifacts.insert("plan".into(), plan_markdown);
    if let Some(task) = tasks.get(active_task) {
        artifacts.insert("task".into(), format!("Task {}/{}: {}", active_task + 1, tasks.len(), task.text));
    }
    let run = new_run_base(
        blueprint,
        org,
        harness_repo,
        workdir,
        server,
        RunSource::Plan { path: plan_path, title: plan_title, tasks, active_task },
        status,
        artifacts,
        Vec::new(),
    );
    save_run(&run);
    Ok(run)
}

/// Runs stages until the blueprint finishes, fails, or pauses at a gate / session / PR.
/// Blocking: call off the main thread.
pub fn advance_until_pause(run_id: &str) -> Result<BlueprintRun, String> {
    let mut run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    let mut guard = 0u32;
    while run.status == RunStatus::Running && guard < 32 {
        guard += 1;
        step_once(&mut run);
        run.updated_at = Utc::now();
        save_run(&run);
    }
    Ok(run)
}

/// Re-checks every run currently paused in `WaitingOnPr` and advances any whose PR settled.
/// Blocking: call off the main thread. Returns the run IDs whose status changed or need a session tell.
pub fn poll_pr_runs() -> Vec<String> {
    let waiting: Vec<BlueprintRun> = list_runs().into_iter().filter(|r| r.status == RunStatus::WaitingOnPr).collect();
    let mut changed = Vec::new();
    for mut run in waiting {
        let before = (run.status, run.current_stage.clone(), run.pending_session_message.clone());
        run.status = RunStatus::Running;
        step_once(&mut run);
        run.updated_at = Utc::now();
        save_run(&run);
        if run.status == RunStatus::Running {
            let _ = advance_until_pause(&run.id);
            changed.push(run.id);
        } else if (run.status, run.current_stage.clone(), run.pending_session_message.clone()) != before {
            changed.push(run.id);
        }
    }
    changed
}

/// Commits `- [x]` checkoffs for completed Plan tasks back to the harness repo on GitHub.
/// Blocking: call off the main thread AFTER confirming with the user.
pub fn commit_plan_checkoff(run_id: &str, token: &str) -> Result<Option<String>, String> {
    let run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    let (plan_path, plan_title) = match &run.source {
        RunSource::Plan { path, title, .. } => (path.clone(), title.clone()),
        _ => return Err("This run is not a Plan run.".into()),
    };
    let harness = run.harness_repo.as_deref().ok_or("No harness repository recorded for this run.")?;
    let indices = run.completed_plan_indices();
    if indices.is_empty() {
        return Err("No completed plan tasks to check off yet.".into());
    }
    let headline = format!("Check off completed tasks in {plan_title}");
    let res = crate::review_record::commit_file(token, harness, &plan_path, &headline, &|existing| {
        let existing = existing?;
        crate::blueprints::check_off_plan_tasks(existing, &indices)
    })?;
    if let Some(org) = &run.org {
        crate::harness_git::refetch(org, harness);
    }
    Ok(res)
}

/// Executes the run's current stage once and updates its state.
pub fn step_once(run: &mut BlueprintRun) {
    if run.status != RunStatus::Running {
        return;
    }
    let Some(stage) = run.blueprint.stage(&run.current_stage).cloned() else {
        run.status = RunStatus::Failed;
        run.error = Some(format!("Unknown stage '{}'.", run.current_stage));
        return;
    };
    let visits = run.visit_counts.entry(stage.id.clone()).or_insert(0);
    *visits += 1;
    let limit = run.blueprint.limits.max_stage_visits.max(1);
    if *visits > limit {
        run.status = RunStatus::Failed;
        run.error = Some(format!("Stage '{}' exceeded max visits ({limit}).", stage.display_title()));
        mark_active_task(run, TaskStatus::Failed);
        return;
    }

    let started = Utc::now();
    let task_index = run.active_task_index();

    match stage.mode {
        StageMode::Gate => {
            let gate = stage.gate.clone().unwrap_or_else(|| crate::blueprints::Gate {
                title: stage.display_title(),
                prompt: stage.prompt.clone(),
                when_semantic: None,
            });
            pause_at_gate(run, &stage, gate, None);
        }
        StageMode::Interactive => {
            let brief = build_stage_prompt(run, &stage, None);
            run.session_brief = Some(brief.clone());
            // On a loop-back into an already-bound live session, queue a concise
            // feedback message so the workspace injects it straight into that tab.
            if run.session_launch_id.is_some() {
                run.pending_session_message = Some(build_loopback_message(run, &stage));
            }
            run.status = RunStatus::WaitingOnSession;
            run.history.push(StageExecution {
                stage_id: stage.id.clone(),
                stage_title: stage.display_title(),
                task_index,
                mode: stage.mode,
                worker: stage.worker.clone(),
                status: "waiting".into(),
                started_at: started,
                finished_at: None,
                exit_code: None,
                summary: if run.session_launch_id.is_some() {
                    "Loop-back findings queued for linked coding session.".into()
                } else {
                    "Ready for interactive coding session.".into()
                },
                transition_to: None,
                transition_reason: None,
            });
        }
        StageMode::Pr => {
            let pr_urls = run.resolved_pr_urls();
            if pr_urls.is_empty() {
                run.status = RunStatus::WaitingOnPr;
                run.history.push(StageExecution {
                    stage_id: stage.id.clone(),
                    stage_title: stage.display_title(),
                    task_index,
                    mode: stage.mode,
                    worker: None,
                    status: "waiting".into(),
                    started_at: started,
                    finished_at: Some(Utc::now()),
                    exit_code: None,
                    summary: "Waiting for a pull request to be opened by the session.".into(),
                    transition_to: None,
                    transition_reason: None,
                });
                return;
            }
            let Some(token) = crate::auth::token() else {
                run.status = RunStatus::WaitingOnPr;
                return;
            };
            let viewer = crate::auth::saved_viewer().map(|v| v.login).unwrap_or_default();
            let prs = crate::work_live::pull_requests(&token, &pr_urls, &viewer);
            let Some(pr) = prs.first() else {
                run.status = RunStatus::WaitingOnPr;
                return;
            };
            let pr_ctx = PrContext::from_work_pr(pr);
            let report = format!(
                "{}#{} {}\nCI: {} (failed: {}, pending: {}, passed: {})\nReview: {}\nConflicts: {}\nUnresolved feedback: {}",
                pr.repo,
                pr.number,
                pr.title,
                pr_ctx.ci,
                pr.failed.len(),
                pr.pending.len(),
                pr.passed,
                pr_ctx.review.as_deref().unwrap_or("PENDING"),
                pr_ctx.conflicts,
                pr_ctx.unresolved
            );
            let output_key = stage.outputs.first().cloned().unwrap_or_else(|| "pr_status".into());
            run.artifacts.insert(output_key.clone(), report.clone());
            write_artifact(&run.id, &output_key, &report);

            let (next, reason) = evaluate_transitions_with_pr(run, &stage, Some(0), &report, Some(&pr_ctx));
            match next {
                Some(target) => {
                    run.history.push(StageExecution {
                        stage_id: stage.id.clone(),
                        stage_title: stage.display_title(),
                        task_index,
                        mode: stage.mode,
                        worker: None,
                        status: "done".into(),
                        started_at: started,
                        finished_at: Some(Utc::now()),
                        exit_code: Some(0),
                        summary: format!("{}#{}: CI {}, review {}", pr.repo.rsplit('/').next().unwrap_or(&pr.repo), pr.number, pr_ctx.ci, pr_ctx.review.as_deref().unwrap_or("pending")),
                        transition_to: Some(target.clone()),
                        transition_reason: reason,
                    });
                    apply_next_stage(run, Some(target));
                }
                None => {
                    // Still pending CI or review: stay parked in WaitingOnPr without incrementing visit error.
                    if let Some(v) = run.visit_counts.get_mut(&stage.id) {
                        *v = v.saturating_sub(1);
                    }
                    run.status = RunStatus::WaitingOnPr;
                }
            }
        }
        StageMode::Command => {
            let (exit_code, output) = run_commands(&stage.commands, &run.workdir, run.server.as_ref());
            run.last_exit_code = Some(exit_code);
            let output_key = stage.outputs.first().cloned().unwrap_or_else(|| format!("{}_log", stage.id));
            run.artifacts.insert(output_key.clone(), output.clone());
            write_artifact(&run.id, &output_key, &output);

            let summary = if exit_code == 0 {
                format!("Passed ({} command{}).", stage.commands.len(), if stage.commands.len() == 1 { "" } else { "s" })
            } else {
                format!("Exited with status {exit_code}: {}", first_non_empty_line(&output))
            };

            if let Some(gate) = &stage.gate {
                if should_pause_gate(run, gate, &output) {
                    run.history.push(StageExecution {
                        stage_id: stage.id.clone(),
                        stage_title: stage.display_title(),
                        task_index,
                        mode: stage.mode,
                        worker: None,
                        status: if exit_code == 0 { "done".into() } else { "failed".into() },
                        started_at: started,
                        finished_at: Some(Utc::now()),
                        exit_code: Some(exit_code),
                        summary,
                        transition_to: None,
                        transition_reason: None,
                    });
                    pause_at_gate(run, &stage, gate.clone(), None);
                    return;
                }
            }

            let (next, reason) = evaluate_transitions(run, &stage, Some(exit_code), &output);
            run.history.push(StageExecution {
                stage_id: stage.id.clone(),
                stage_title: stage.display_title(),
                task_index,
                mode: stage.mode,
                worker: None,
                status: if exit_code == 0 { "done".into() } else { "failed".into() },
                started_at: started,
                finished_at: Some(Utc::now()),
                exit_code: Some(exit_code),
                summary,
                transition_to: next.clone(),
                transition_reason: reason,
            });
            apply_next_stage(run, next);
        }
        StageMode::Headless => {
            let specialists = if run.server.is_none() { crate::workflows::specialists(&run.workdir) } else { Vec::new() };
            let spec = stage.worker.as_deref().and_then(|w| specialists.iter().find(|s| s.name.eq_ignore_ascii_case(w)));
            let provider = stage
                .provider
                .as_deref()
                .or_else(|| spec.and_then(|s| s.provider.as_deref()))
                .and_then(crate::agent::Provider::parse)
                .unwrap_or_else(crate::agent::default_provider);
            let model = stage.model.clone().or_else(|| spec.and_then(|s| s.model.clone()));
            let prompt = build_stage_prompt(run, &stage, spec);

            match crate::work_flow::ask_agent_on(provider, run.server.as_ref(), &run.workdir, &prompt, model.as_deref(), Duration::from_secs(15 * 60)) {
                Ok(reply) => {
                    let output_key = stage.outputs.first().cloned().unwrap_or_else(|| format!("{}_output", stage.id));
                    run.artifacts.insert(output_key.clone(), reply.clone());
                    write_artifact(&run.id, &output_key, &reply);

                    let summary = first_non_empty_line(&reply);
                    if let Some(gate) = &stage.gate {
                        if should_pause_gate(run, gate, &reply) {
                            run.history.push(StageExecution {
                                stage_id: stage.id.clone(),
                                stage_title: stage.display_title(),
                                task_index,
                                mode: stage.mode,
                                worker: stage.worker.clone(),
                                status: "done".into(),
                                started_at: started,
                                finished_at: Some(Utc::now()),
                                exit_code: Some(0),
                                summary,
                                transition_to: None,
                                transition_reason: None,
                            });
                            pause_at_gate(run, &stage, gate.clone(), None);
                            return;
                        }
                    }

                    let (next, reason) = evaluate_transitions(run, &stage, Some(0), &reply);
                    run.history.push(StageExecution {
                        stage_id: stage.id.clone(),
                        stage_title: stage.display_title(),
                        task_index,
                        mode: stage.mode,
                        worker: stage.worker.clone(),
                        status: "done".into(),
                        started_at: started,
                        finished_at: Some(Utc::now()),
                        exit_code: Some(0),
                        summary,
                        transition_to: next.clone(),
                        transition_reason: reason,
                    });
                    apply_next_stage(run, next);
                }
                Err(error) => {
                    run.status = RunStatus::Failed;
                    run.error = Some(error.clone());
                    mark_active_task(run, TaskStatus::Failed);
                    run.history.push(StageExecution {
                        stage_id: stage.id.clone(),
                        stage_title: stage.display_title(),
                        task_index,
                        mode: stage.mode,
                        worker: stage.worker.clone(),
                        status: "failed".into(),
                        started_at: started,
                        finished_at: Some(Utc::now()),
                        exit_code: Some(1),
                        summary: error,
                        transition_to: None,
                        transition_reason: None,
                    });
                }
            }
        }
    }
}

/// Resolves a waiting human gate (from the Blueprints UI, Marra, or phone API).
pub fn decide_gate(run_id: &str, approved: bool, note: Option<&str>) -> Result<BlueprintRun, String> {
    let mut run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    let Some(gate) = run.pending_gate.take() else {
        return Err("This run is not waiting at a gate.".into());
    };
    let decision = if approved { "approved" } else { "changes_requested" };
    run.last_gate_decision = Some(decision.into());
    if let Some(note) = note.map(str::trim).filter(|n| !n.is_empty()) {
        run.artifacts.insert("gate_feedback".into(), note.to_string());
        write_artifact(&run.id, "gate_feedback", note);
    }
    let stage = run.blueprint.stage(&gate.stage_id).cloned();
    let (next, reason) = match &stage {
        Some(stage) => evaluate_transitions(&run, stage, run.last_exit_code, note.unwrap_or("")),
        None => (Some(DONE_STAGE.into()), Some("Stage missing".into())),
    };
    let now = Utc::now();
    run.history.push(StageExecution {
        stage_id: gate.stage_id.clone(),
        stage_title: gate.title.clone(),
        task_index: run.active_task_index(),
        mode: StageMode::Gate,
        worker: Some("human".into()),
        status: decision.into(),
        started_at: gate.opened_at,
        finished_at: Some(now),
        exit_code: None,
        summary: match note.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => format!("{}: {n}", if approved { "Approved" } else { "Changes requested" }),
            None => if approved { "Approved".into() } else { "Changes requested".into() },
        },
        transition_to: next.clone(),
        transition_reason: reason,
    });
    run.status = RunStatus::Running;
    mark_active_task(&mut run, TaskStatus::Running);
    apply_next_stage(&mut run, next);
    run.updated_at = now;
    save_run(&run);
    Ok(run)
}

/// Marks an `Interactive` session stage finished and advances the blueprint.
pub fn complete_interactive_stage(run_id: &str, note: Option<&str>) -> Result<BlueprintRun, String> {
    let mut run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    if run.status != RunStatus::WaitingOnSession {
        return Err("This run is not waiting on an interactive session.".into());
    }
    let Some(stage) = run.blueprint.stage(&run.current_stage).cloned() else {
        return Err(format!("Stage '{}' not found.", run.current_stage));
    };
    let summary_text = note.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Interactive session completed.");
    let output_key = stage.outputs.first().cloned().unwrap_or_else(|| format!("{}_output", stage.id));
    run.artifacts.insert(output_key.clone(), summary_text.to_string());
    write_artifact(&run.id, &output_key, summary_text);
    run.pending_session_message = None;

    if let Some(last) = run.history.last_mut().filter(|h| h.stage_id == stage.id && h.finished_at.is_none()) {
        last.status = "done".into();
        last.finished_at = Some(Utc::now());
        last.summary = summary_text.to_string();
    }

    if let Some(gate) = &stage.gate {
        if should_pause_gate(&run, gate, summary_text) {
            pause_at_gate(&mut run, &stage, gate.clone(), None);
            run.updated_at = Utc::now();
            save_run(&run);
            return Ok(run);
        }
    }

    let (next, reason) = evaluate_transitions(&run, &stage, Some(0), summary_text);
    if let Some(last) = run.history.last_mut().filter(|h| h.stage_id == stage.id) {
        last.transition_to = next.clone();
        last.transition_reason = reason;
    }
    run.status = RunStatus::Running;
    apply_next_stage(&mut run, next);
    run.updated_at = Utc::now();
    save_run(&run);
    Ok(run)
}

pub fn cancel_run(run_id: &str) -> Result<BlueprintRun, String> {
    let mut run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    run.status = RunStatus::Cancelled;
    run.pending_gate = None;
    run.pending_session_message = None;
    run.updated_at = Utc::now();
    save_run(&run);
    Ok(run)
}

pub fn skip_plan_task(run_id: &str, task_index: usize) -> Result<BlueprintRun, String> {
    let mut run = load_run(run_id).ok_or_else(|| format!("Run '{run_id}' not found."))?;
    let is_active = if let RunSource::Plan { tasks, active_task, .. } = &mut run.source {
        let Some(task) = tasks.get_mut(task_index) else {
            return Err("Task index out of range.".into());
        };
        task.status = TaskStatus::Skipped;
        *active_task == task_index
    } else {
        return Err("This run is not a Plan run.".into());
    };
    if is_active {
        run.pending_gate = None;
        advance_plan_task(&mut run);
    }
    run.updated_at = Utc::now();
    save_run(&run);
    Ok(run)
}

// MARK: - Automatic triggers

/// Candidate issue info for `IssueLabel` auto-triggers.
#[derive(Clone, Debug)]
pub struct TriggerIssue {
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub labels: Vec<String>,
}

fn load_triggered() -> BTreeSet<String> {
    std::fs::read(triggered_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<BTreeSet<String>>(&b).ok())
        .unwrap_or_default()
}

fn save_triggered(set: &BTreeSet<String>) {
    let path = triggered_file();
    if let Ok(bytes) = serde_json::to_vec_pretty(set) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Checks all blueprints with `auto_trigger: true` against open issues and Your Work,
/// starting deduplicated runs for any newly matched triggers. Blocking: call off main thread.
pub fn evaluate_auto_triggers(
    org: &str,
    harness: Option<&str>,
    workdir: &Path,
    server: Option<&crate::servers::Server>,
    issues: &[TriggerIssue],
    work: &crate::work::Work,
) -> Vec<BlueprintRun> {
    let bps: Vec<Blueprint> = crate::blueprints::offered(Some(org), harness)
        .into_iter()
        .map(|o| o.blueprint)
        .filter(|b| b.auto_trigger)
        .collect();
    if bps.is_empty() {
        return Vec::new();
    }
    let mut seen = load_triggered();
    let mut started = Vec::new();
    for bp in bps {
        for trigger in &bp.triggers {
            match trigger.kind {
                TriggerKind::IssueLabel => {
                    let Some(target) = trigger.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) else { continue };
                    for issue in issues {
                        if !issue.labels.iter().any(|l| l.eq_ignore_ascii_case(target)) {
                            continue;
                        }
                        let key = format!("{}:issue:{}#{}", bp.id, issue.repo, issue.number);
                        if !seen.insert(key) {
                            continue;
                        }
                        if let Ok(run) = start_issue(
                            bp.clone(),
                            issue.repo.clone(),
                            issue.number,
                            issue.title.clone(),
                            issue.url.clone(),
                            String::new(),
                            Some(org.to_string()),
                            harness.map(str::to_string),
                            workdir.to_path_buf(),
                            server.cloned(),
                        ) {
                            started.push(run);
                        }
                    }
                }
                TriggerKind::ReviewRequested => {
                    for pr in work.reviews.iter().filter(|p| !p.draft) {
                        let key = format!("{}:review:{}", bp.id, pr.url);
                        if !seen.insert(key) {
                            continue;
                        }
                        let req = format!("Review {}#{} ({})\nURL: {}", pr.repo, pr.number, pr.title, pr.url);
                        if let Ok(mut run) = start_manual(
                            bp.clone(),
                            req,
                            Some(org.to_string()),
                            harness.map(str::to_string),
                            workdir.to_path_buf(),
                            server.cloned(),
                        ) {
                            run.pr_urls.push(pr.url.clone());
                            run.artifacts.insert("pr_url".into(), pr.url.clone());
                            save_run(&run);
                            started.push(run);
                        }
                    }
                }
                TriggerKind::CiFailed => {
                    for pr in work.mine.iter().filter(|p| p.needs() == Some("Checks failing")) {
                        let key = format!("{}:ci:{}:{}", bp.id, pr.url, pr.updated.timestamp());
                        if !seen.insert(key) {
                            continue;
                        }
                        let req = format!("Fix failing CI on {}#{} ({})\nURL: {}", pr.repo, pr.number, pr.title, pr.url);
                        if let Ok(mut run) = start_manual(
                            bp.clone(),
                            req,
                            Some(org.to_string()),
                            harness.map(str::to_string),
                            workdir.to_path_buf(),
                            server.cloned(),
                        ) {
                            run.pr_urls.push(pr.url.clone());
                            run.artifacts.insert("pr_url".into(), pr.url.clone());
                            save_run(&run);
                            started.push(run);
                        }
                    }
                }
                TriggerKind::Manual | TriggerKind::Plan | TriggerKind::Schedule => {}
            }
        }
    }
    if !started.is_empty() {
        save_triggered(&seen);
        for run in &started {
            let _ = advance_until_pause(&run.id);
        }
    }
    started
}

// MARK: - Observability & Metrics

#[derive(Clone, Debug, Default)]
pub struct StageMetric {
    pub stage_id: String,
    pub executions: usize,
    pub avg_secs: i64,
    pub loop_backs: usize,
    pub failures: usize,
}

#[derive(Clone, Debug, Default)]
pub struct BlueprintMetrics {
    pub total_runs: usize,
    pub active_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub total_gates: usize,
    pub approved_gates: usize,
    pub avg_gate_wait_secs: i64,
    pub stages: Vec<StageMetric>,
}

/// Aggregates throughput, gate latency, and per-stage bottleneck metrics across runs.
pub fn compute_metrics(runs: &[BlueprintRun]) -> BlueprintMetrics {
    let mut metrics = BlueprintMetrics { total_runs: runs.len(), ..Default::default() };
    let mut gate_wait_total: i64 = 0;
    // (executions, total_secs, loop_backs, failures)
    let mut by_stage: BTreeMap<String, (usize, i64, usize, usize)> = BTreeMap::new();

    for run in runs {
        match run.status {
            RunStatus::Done => metrics.completed_runs += 1,
            RunStatus::Failed => metrics.failed_runs += 1,
            RunStatus::Running | RunStatus::WaitingAtGate | RunStatus::WaitingOnSession | RunStatus::WaitingOnPr => metrics.active_runs += 1,
            RunStatus::Cancelled => {}
        }
        for step in &run.history {
            if step.mode == StageMode::Gate {
                metrics.total_gates += 1;
                if step.status == "approved" {
                    metrics.approved_gates += 1;
                }
                gate_wait_total += step.duration_secs();
            }
            let entry = by_stage.entry(step.stage_id.clone()).or_default();
            entry.0 += 1;
            entry.1 += step.duration_secs();
            if step.transition_to.as_deref().is_some_and(|to| run.blueprint.is_loop_edge(&step.stage_id, to)) {
                entry.2 += 1;
            }
            if step.status == "failed" {
                entry.3 += 1;
            }
        }
    }
    if metrics.total_gates > 0 {
        metrics.avg_gate_wait_secs = gate_wait_total / metrics.total_gates as i64;
    }
    let mut stages: Vec<StageMetric> = by_stage
        .into_iter()
        .map(|(stage_id, (executions, total_secs, loop_backs, failures))| StageMetric {
            stage_id,
            executions,
            avg_secs: if executions > 0 { total_secs / executions as i64 } else { 0 },
            loop_backs,
            failures,
        })
        .collect();
    stages.sort_by(|a, b| (b.loop_backs + b.failures).cmp(&(a.loop_backs + a.failures)).then_with(|| b.avg_secs.cmp(&a.avg_secs)));
    metrics.stages = stages;
    metrics
}

/// Compact Markdown/text summary of all runs, for Marra's `list_blueprints` MCP tool.
pub fn describe_runs(runs: &[BlueprintRun]) -> String {
    if runs.is_empty() {
        return "No blueprint runs yet.".into();
    }
    runs.iter()
        .take(20)
        .map(|r| {
            let plan = r.plan_progress().map(|(d, t)| format!(", plan {d}/{t}")).unwrap_or_default();
            let gate = r.pending_gate.as_ref().map(|g| format!(", WAITING AT GATE: {}", g.title)).unwrap_or_default();
            format!("- id {}: {} on \"{}\" — {} (stage {}{plan}{gate})", r.id, r.blueprint.name, r.source.title(), r.status.label(), r.current_stage)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Detailed view of one blueprint run, for Marra's `inspect_blueprint_run` MCP tool.
pub fn describe_run_detail(run: &BlueprintRun) -> String {
    let mut lines = vec![
        format!("Blueprint run {} — {} ({})", run.id, run.blueprint.name, run.status.label()),
        format!("Source: {}", run.source.title()),
        format!("Current stage: {}", run.current_stage),
    ];
    if let Some(gate) = &run.pending_gate {
        lines.push(format!("Pending gate: {} — {}", gate.title, gate.prompt));
    }
    if let RunSource::Plan { tasks, .. } = &run.source {
        lines.push(format!("\nPlan checklist ({}/{}):", run.plan_progress().map(|p| p.0).unwrap_or(0), tasks.len()));
        for t in tasks {
            lines.push(format!("- [{}] {}", t.status.label(), t.text));
        }
    }
    if !run.history.is_empty() {
        lines.push("\nRecent stages:".into());
        for step in run.history.iter().rev().take(10) {
            let next = step.transition_to.as_deref().map(|n| format!(" -> {n}")).unwrap_or_default();
            let why = step.transition_reason.as_deref().map(|w| format!(" ({w})")).unwrap_or_default();
            lines.push(format!("- {} [{}]: {}{next}{why}", step.stage_title, step.status, step.summary));
        }
    }
    lines.join("\n")
}

// MARK: - Internal helpers

fn pause_at_gate(run: &mut BlueprintRun, stage: &Stage, gate: crate::blueprints::Gate, reason: Option<String>) {
    run.status = RunStatus::WaitingAtGate;
    mark_active_task(run, TaskStatus::WaitingAtGate);
    run.pending_gate = Some(PendingGate {
        stage_id: stage.id.clone(),
        title: if gate.title.trim().is_empty() { stage.display_title() } else { gate.title },
        prompt: gate.prompt,
        opened_at: Utc::now(),
        reason,
    });
}

fn mark_active_task(run: &mut BlueprintRun, status: TaskStatus) {
    if let RunSource::Plan { tasks, active_task, .. } = &mut run.source {
        if let Some(task) = tasks.get_mut(*active_task) {
            task.status = status;
        }
    }
}

fn apply_next_stage(run: &mut BlueprintRun, next: Option<String>) {
    match next.as_deref() {
        None | Some(DONE_STAGE) => {
            if matches!(run.source, RunSource::Plan { .. }) {
                mark_active_task(run, TaskStatus::Done);
                advance_plan_task(run);
            } else {
                run.status = RunStatus::Done;
            }
        }
        Some(stage_id) => {
            run.current_stage = stage_id.to_string();
        }
    }
}

fn advance_plan_task(run: &mut BlueprintRun) {
    let next_idx = if let RunSource::Plan { tasks, .. } = &run.source {
        tasks.iter().position(|t| t.status == TaskStatus::Pending)
    } else {
        None
    };
    match next_idx {
        Some(idx) => {
            if let RunSource::Plan { tasks, active_task, .. } = &mut run.source {
                *active_task = idx;
                tasks[idx].status = TaskStatus::Running;
                let total = tasks.len();
                let text = tasks[idx].text.clone();
                run.artifacts.insert("task".into(), format!("Task {}/{}: {text}", idx + 1, total));
            }
            run.visit_counts.clear();
            run.last_gate_decision = None;
            run.last_exit_code = None;
            run.session_launch_id = None;
            run.session_brief = None;
            run.pending_session_message = None;
            run.current_stage = run.blueprint.entry.clone();
            run.status = RunStatus::Running;
        }
        None => {
            run.status = RunStatus::Done;
        }
    }
}

#[derive(Clone, Debug)]
struct PrContext {
    ci: &'static str,
    review: Option<String>,
    conflicts: bool,
    unresolved: u32,
}

impl PrContext {
    fn from_work_pr(pr: &crate::work_panel::WorkPr) -> Self {
        let ci = if !pr.failed.is_empty() {
            "failure"
        } else if !pr.pending.is_empty() {
            "pending"
        } else {
            "success"
        };
        Self {
            ci,
            review: pr.review.clone(),
            conflicts: pr.conflicts,
            unresolved: pr.feedback.len() as u32,
        }
    }
}

/// Evaluates outgoing transitions for `stage`: deterministic rules first, then
/// semantic Foreman rules, then `default: true`, then unconditional first edge.
pub fn evaluate_transitions(
    run: &BlueprintRun,
    stage: &Stage,
    exit_code: Option<i32>,
    stage_output: &str,
) -> (Option<String>, Option<String>) {
    let (next, reason) = evaluate_transitions_with_pr(run, stage, exit_code, stage_output, None);
    if next.is_some() {
        return (next, reason);
    }
    (Some(DONE_STAGE.into()), Some("No transition matched".into()))
}

fn evaluate_transitions_with_pr(
    run: &BlueprintRun,
    stage: &Stage,
    exit_code: Option<i32>,
    stage_output: &str,
    pr: Option<&PrContext>,
) -> (Option<String>, Option<String>) {
    if stage.to.is_empty() {
        return (Some(DONE_STAGE.into()), Some("End of pipeline".into()));
    }
    let metrics = parse_review_counts(stage_output);
    // 1. Deterministic `when:` expressions.
    for edge in &stage.to {
        if let Some(expr) = &edge.when {
            if eval_deterministic(expr, run.last_gate_decision.as_deref(), exit_code, metrics, pr) {
                return (Some(edge.stage.clone()), Some(format!("Matched `{expr}`")));
            }
        }
    }
    // 2. Semantic Foreman routing (`when_semantic:`).
    let semantic_edges: Vec<&Transition> = stage.to.iter().filter(|e| e.when_semantic.is_some()).collect();
    if !semantic_edges.is_empty() {
        if let Some((chosen, reason)) = ask_foreman_route(run, stage, &semantic_edges, stage_output) {
            return (Some(chosen), Some(reason));
        }
    }
    // 3. Explicit default edge.
    if let Some(edge) = stage.to.iter().find(|e| e.default) {
        return (Some(edge.stage.clone()), Some("Default transition".into()));
    }
    // 4. First unconditional edge.
    if let Some(edge) = stage.to.iter().find(|e| e.when.is_none() && e.when_semantic.is_none()) {
        return (Some(edge.stage.clone()), Some("Next stage".into()));
    }
    (None, None)
}

#[derive(Clone, Copy, Default)]
struct ReviewCounts {
    blockers: u32,
    majors: u32,
}

fn parse_review_counts(text: &str) -> ReviewCounts {
    if let Some(v) = crate::agent::extract_json_value(text, |v| v.is_object() && v["findings"].is_array()) {
        let mut out = ReviewCounts::default();
        for f in v["findings"].as_array().into_iter().flatten() {
            match f["severity"].as_str().unwrap_or("").to_ascii_lowercase().as_str() {
                "blocker" | "critical" => out.blockers += 1,
                "major" | "high" => out.majors += 1,
                _ => {}
            }
        }
        return out;
    }
    ReviewCounts::default()
}

/// Evaluates deterministic predicates supported in blueprint YAML.
fn eval_deterministic(
    expr: &str,
    gate: Option<&str>,
    exit_code: Option<i32>,
    counts: ReviewCounts,
    pr: Option<&PrContext>,
) -> bool {
    let normalized = expr.trim().to_ascii_lowercase();
    if normalized.contains(" or ") {
        return normalized.split(" or ").any(|part| eval_deterministic(part, gate, exit_code, counts, pr));
    }
    if normalized.contains(" and ") {
        return normalized.split(" and ").all(|part| eval_deterministic(part, gate, exit_code, counts, pr));
    }
    let parts: Vec<&str> = normalized.split_whitespace().collect();
    if parts.len() != 3 {
        return false;
    }
    let (lhs, op, rhs) = (parts[0], parts[1], parts[2]);
    match lhs {
        "gate" => match op {
            "==" => gate.is_some_and(|g| g.eq_ignore_ascii_case(rhs)),
            "!=" => gate.is_some_and(|g| !g.eq_ignore_ascii_case(rhs)),
            _ => false,
        },
        "exit_code" => {
            let (Some(code), Ok(target)) = (exit_code, rhs.parse::<i32>()) else { return false };
            compare_i64(code as i64, op, target as i64)
        }
        "blockers" => rhs.parse::<i64>().is_ok_and(|target| compare_i64(counts.blockers as i64, op, target)),
        "majors" => rhs.parse::<i64>().is_ok_and(|target| compare_i64(counts.majors as i64, op, target)),
        "ci" => pr.is_some_and(|p| match op {
            "==" => p.ci.eq_ignore_ascii_case(rhs),
            "!=" => !p.ci.eq_ignore_ascii_case(rhs),
            _ => false,
        }),
        "review" => pr.is_some_and(|p| match op {
            "==" => p.review.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(rhs)),
            "!=" => p.review.as_deref().is_none_or(|r| !r.eq_ignore_ascii_case(rhs)),
            _ => false,
        }),
        "conflicts" => pr.is_some_and(|p| match (op, rhs) {
            ("==", "true") | ("!=", "false") => p.conflicts,
            ("==", "false") | ("!=", "true") => !p.conflicts,
            _ => false,
        }),
        "unresolved" => pr.is_some_and(|p| rhs.parse::<i64>().is_ok_and(|target| compare_i64(p.unresolved as i64, op, target))),
        _ => false,
    }
}

fn compare_i64(lhs: i64, op: &str, rhs: i64) -> bool {
    match op {
        "==" => lhs == rhs,
        "!=" => lhs != rhs,
        ">" => lhs > rhs,
        ">=" => lhs >= rhs,
        "<" => lhs < rhs,
        "<=" => lhs <= rhs,
        _ => false,
    }
}

fn should_pause_gate(run: &BlueprintRun, gate: &crate::blueprints::Gate, output: &str) -> bool {
    let Some(condition) = &gate.when_semantic else {
        return true;
    };
    let prompt = format!(
        "You are the Foreman deciding whether a human gate should pause this blueprint run.\n\
         Gate: {}\nCondition for pausing: {condition}\n\nStage output:\n{output}\n\n\
         Reply ONLY with JSON: {{\"pause\": true|false, \"reason\": \"one short sentence\"}}",
        gate.title
    );
    let provider = crate::agent::default_provider();
    match crate::work_flow::ask_agent_on(provider, run.server.as_ref(), &run.workdir, &prompt, None, Duration::from_secs(90)) {
        Ok(reply) => crate::agent::extract_json_value(&reply, |v| v.is_object() && v["pause"].is_boolean())
            .and_then(|v| v["pause"].as_bool())
            .unwrap_or(true),
        Err(_) => true,
    }
}

fn ask_foreman_route(
    run: &BlueprintRun,
    stage: &Stage,
    candidates: &[&Transition],
    output: &str,
) -> Option<(String, String)> {
    let options: String = candidates
        .iter()
        .enumerate()
        .map(|(i, e)| format!("{}. stage=\"{}\" when: {}", i + 1, e.stage, e.when_semantic.as_deref().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n");
    let fallback = stage.to.iter().find(|e| e.default).map(|e| e.stage.as_str()).unwrap_or(DONE_STAGE);
    let prompt = format!(
        "You are the Foreman routing a software factory blueprint after stage '{}' ({}).\n\n\
         Candidate semantic transitions:\n{options}\n\n\
         If none of the semantic conditions clearly apply, choose \"{fallback}\".\n\n\
         Stage output (truncated):\n{}\n\n\
         Reply ONLY with JSON: {{\"stage\": \"<stage_id>\", \"reason\": \"one short sentence\"}}",
        stage.id,
        stage.display_title(),
        output.chars().take(4000).collect::<String>()
    );
    let provider = crate::agent::default_provider();
    let reply = crate::work_flow::ask_agent_on(provider, run.server.as_ref(), &run.workdir, &prompt, None, Duration::from_secs(90)).ok()?;
    let value = crate::agent::extract_json_value(&reply, |v| v.is_object() && v["stage"].is_string())?;
    let chosen = value["stage"].as_str()?.trim().to_string();
    let valid = candidates.iter().any(|c| c.stage == chosen) || chosen == fallback;
    if !valid {
        return None;
    }
    let reason = value["reason"].as_str().map(str::trim).filter(|r| !r.is_empty()).unwrap_or("Foreman semantic route");
    Some((chosen, format!("Foreman: {reason}")))
}

fn build_loopback_message(run: &BlueprintRun, stage: &Stage) -> String {
    let mut parts = vec![format!("Blueprint \"{}\" looped back to stage \"{}\". Please address the following:", run.blueprint.name, stage.display_title())];
    for key in ["gate_feedback", "review_findings", "verify_log", "pr_status"] {
        if let Some(val) = run.artifacts.get(key).filter(|v| !v.trim().is_empty()) {
            parts.push(format!("## {key}\n{}", val.chars().take(3000).collect::<String>()));
        }
    }
    parts.join("\n\n")
}

fn build_stage_prompt(run: &BlueprintRun, stage: &Stage, spec: Option<&crate::workflows::Specialist>) -> String {
    let mut out = String::new();
    if let Some(spec) = spec {
        out.push_str(&spec.soul);
        out.push_str("\n\n");
        if let Some(focus) = spec.focus.as_deref().filter(|f| !f.is_empty()) {
            out.push_str(&format!("Focus on: {focus}\n\n"));
        }
    }
    out.push_str(&format!("Blueprint: {} — Stage: {}\n\n", run.blueprint.name, stage.display_title()));
    if !stage.prompt.trim().is_empty() {
        out.push_str(stage.prompt.trim());
        out.push_str("\n\n");
    }
    for key in &stage.inputs {
        if let Some(val) = run.artifacts.get(key).filter(|v| !v.trim().is_empty()) {
            out.push_str(&format!("## Input: {key}\n\n{}\n\n", val.chars().take(8000).collect::<String>()));
        }
    }
    if let Some(feedback) = run.artifacts.get("gate_feedback").filter(|v| !v.trim().is_empty()) {
        out.push_str(&format!("## Human feedback from previous gate\n\n{feedback}\n\n"));
    }
    out
}

fn run_commands(commands: &[String], workdir: &Path, server: Option<&crate::servers::Server>) -> (i32, String) {
    let mut log = String::new();
    for cmd in commands {
        log.push_str(&format!("$ {cmd}\n"));
        let (code, text) = match server {
            Some(server) => {
                let full = format!("cd {} && {cmd}", crate::launch::quote_path(workdir));
                match crate::servers::command(server, &full, None) {
                    Ok(bytes) => (0, String::from_utf8_lossy(&bytes).into_owned()),
                    Err(err) => (1, err),
                }
            }
            None => {
                let shell = crate::paths::shell();
                match Command::new(shell)
                    .args(["-l", "-c", cmd])
                    .current_dir(workdir)
                    .stdin(Stdio::null())
                    .output()
                {
                    Ok(out) => {
                        let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        if !stderr.trim().is_empty() {
                            if !combined.is_empty() && !combined.ends_with('\n') {
                                combined.push('\n');
                            }
                            combined.push_str(&stderr);
                        }
                        (out.status.code().unwrap_or(1), combined)
                    }
                    Err(err) => (1, format!("Couldn't start command: {err}")),
                }
            }
        };
        log.push_str(&text);
        if !log.ends_with('\n') {
            log.push('\n');
        }
        if code != 0 {
            return (code, log);
        }
    }
    (0, log)
}

fn first_non_empty_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Completed.")
        .chars()
        .take(140)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_predicates_evaluate_gate_exit_code_findings_and_pr() {
        let counts = ReviewCounts { blockers: 2, majors: 1 };
        let pr_ok = PrContext { ci: "success", review: Some("APPROVED".into()), conflicts: false, unresolved: 0 };
        let pr_bad = PrContext { ci: "failure", review: Some("CHANGES_REQUESTED".into()), conflicts: true, unresolved: 3 };
        assert!(eval_deterministic("gate == approved", Some("approved"), None, counts, None));
        assert!(!eval_deterministic("gate == approved", Some("changes_requested"), None, counts, None));
        assert!(eval_deterministic("exit_code == 0", None, Some(0), counts, None));
        assert!(eval_deterministic("exit_code != 0", None, Some(2), counts, None));
        assert!(eval_deterministic("blockers > 0 or majors > 0", None, Some(0), counts, None));
        assert!(eval_deterministic("ci == success and review == approved", None, None, counts, Some(&pr_ok)));
        assert!(eval_deterministic("ci == failure or review == changes_requested or conflicts == true", None, None, counts, Some(&pr_bad)));
        assert!(eval_deterministic("unresolved > 0", None, None, counts, Some(&pr_bad)));
    }

    #[test]
    fn parses_structured_review_findings_counts() {
        let reply = "Summary\n```json\n{\"findings\": [{\"severity\": \"blocker\"}, {\"severity\": \"major\"}, {\"severity\": \"minor\"}]}\n```";
        let counts = parse_review_counts(reply);
        assert_eq!(counts.blockers, 1);
        assert_eq!(counts.majors, 1);
    }

    #[test]
    fn aggregates_stage_bottlenecks_and_gate_metrics() {
        let bp = crate::blueprints::feature_delivery_template();
        let now = Utc::now();
        let mut run = new_run_base(bp, None, None, PathBuf::from("."), None, RunSource::Manual { request: "x".into() }, RunStatus::Done, BTreeMap::new(), Vec::new());
        run.history.push(StageExecution {
            stage_id: "review".into(),
            stage_title: "Code Review".into(),
            task_index: None,
            mode: StageMode::Headless,
            worker: Some("reviewer".into()),
            status: "done".into(),
            started_at: now - chrono::Duration::seconds(30),
            finished_at: Some(now),
            exit_code: Some(0),
            summary: "1 blocker".into(),
            transition_to: Some("implement".into()),
            transition_reason: Some("Matched blockers > 0".into()),
        });
        run.history.push(StageExecution {
            stage_id: "plan".into(),
            stage_title: "Review plan".into(),
            task_index: None,
            mode: StageMode::Gate,
            worker: Some("human".into()),
            status: "approved".into(),
            started_at: now - chrono::Duration::seconds(120),
            finished_at: Some(now),
            exit_code: None,
            summary: "Approved".into(),
            transition_to: Some("implement".into()),
            transition_reason: None,
        });
        let m = compute_metrics(&[run]);
        assert_eq!(m.completed_runs, 1);
        assert_eq!(m.total_gates, 1);
        assert_eq!(m.approved_gates, 1);
        assert_eq!(m.avg_gate_wait_secs, 120);
        assert_eq!(m.stages[0].stage_id, "review");
        assert_eq!(m.stages[0].loop_backs, 1);
    }
}
