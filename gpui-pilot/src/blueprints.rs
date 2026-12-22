//! Factory Blueprints: declarative software factories as code (`.gannin/blueprints/*.yaml`
//! in a team's harness, plus personal blueprints in `~/.gannin/blueprints/*.yaml` and
//! built-in starter templates).
//!
//! A blueprint defines a directed graph (with loops) of stages executed by existing
//! Gannin workers (`specialists/*.md`), interactive coding sessions, shell commands,
//! and human-in-the-loop gates routed by deterministic rules or a semantic Foreman.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Reserved target stage name meaning the blueprint (or current plan task) finished.
pub const DONE_STAGE: &str = "done";

/// How a stage executes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageMode {
    /// Headless agent invocation (`work_flow::ask_agent_on`), local or over SSH.
    #[default]
    Headless,
    /// Interactive Gannin session tab that the engineer can steer live.
    Interactive,
    /// One or more shell commands executed in the harness or worktree.
    Command,
    /// Watches the opened pull request until CI passes, review is approved, and bot threads clear.
    Pr,
    /// Pure human approval checkpoint without an agent step.
    Gate,
}

impl StageMode {
    pub const ALL: [StageMode; 5] = [
        StageMode::Headless,
        StageMode::Interactive,
        StageMode::Command,
        StageMode::Pr,
        StageMode::Gate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StageMode::Headless => "Agent",
            StageMode::Interactive => "Session",
            StageMode::Command => "Command",
            StageMode::Pr => "PR Gate",
            StageMode::Gate => "Human Gate",
        }
    }
}

/// Human-in-the-loop gate attached to a stage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// Optional natural-language condition evaluated by Foreman: if omitted,
    /// the gate always pauses for human sign-off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_semantic: Option<String>,
}

/// An outgoing edge from one stage to another (or `done`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub stage: String,
    /// Deterministic predicate (`gate == approved`, `exit_code == 0`, `blockers > 0`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Semantic routing condition evaluated by the Foreman agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_semantic: Option<String>,
    /// Fallback transition when no earlier condition matched.
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
}

impl Transition {
    pub fn condition_label(&self) -> String {
        if let Some(when) = &self.when {
            return when.clone();
        }
        if let Some(sem) = &self.when_semantic {
            return format!("foreman: {sem}");
        }
        if self.default {
            return "default".into();
        }
        "always".into()
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One stage in a Factory Blueprint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub mode: StageMode,
    /// Specialist name from `specialists/<name>.md` (optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Optional override for provider (`claude` or `agy`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Optional override for model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Stage instructions for agent or session stages.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// Shell commands for `Command` stages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// Named artifacts injected into this stage's context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// Named artifacts produced by this stage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    /// Optional human approval gate after the stage runs (or alone for `Gate` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    /// Outgoing transitions evaluated in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<Transition>,
}

impl Stage {
    pub fn display_title(&self) -> String {
        self.title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| title_case(&self.id))
    }

    pub fn has_semantic_routing(&self) -> bool {
        self.to.iter().any(|t| t.when_semantic.is_some())
            || self.gate.as_ref().is_some_and(|g| g.when_semantic.is_some())
    }
}

/// What can launch a blueprint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    #[default]
    Manual,
    Plan,
    IssueLabel,
    ReviewRequested,
    CiFailed,
    Schedule,
}

impl TriggerKind {
    pub fn label(self) -> &'static str {
        match self {
            TriggerKind::Manual => "Manual",
            TriggerKind::Plan => "Plan",
            TriggerKind::IssueLabel => "Issue label",
            TriggerKind::ReviewRequested => "Review requested",
            TriggerKind::CiFailed => "CI failed",
            TriggerKind::Schedule => "Schedule",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trigger {
    pub kind: TriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
}

impl Trigger {
    pub fn describe(&self) -> String {
        match self.kind {
            TriggerKind::IssueLabel => match &self.label {
                Some(label) => format!("Issue label: {label}"),
                None => "Issue label".into(),
            },
            TriggerKind::Schedule => match &self.cron {
                Some(cron) => format!("Schedule: {cron}"),
                None => "Schedule".into(),
            },
            other => other.label().into(),
        }
    }
}

fn default_max_visits() -> u32 {
    5
}

fn default_max_minutes() -> u32 {
    120
}

fn default_max_concurrent() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    #[serde(default = "default_max_visits")]
    pub max_stage_visits: u32,
    #[serde(default = "default_max_minutes")]
    pub max_minutes: u32,
    /// Parallelism cap for independent Plan checklist waves (1 = sequential).
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
    /// Optional soft budget ceiling in USD for agent calls across a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_usd: Option<f64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_stage_visits: default_max_visits(),
            max_minutes: default_max_minutes(),
            max_concurrent: default_max_concurrent(),
            max_cost_usd: None,
        }
    }
}

/// A Factory Blueprint loaded from YAML.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Blueprint {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub entry: String,
    /// When true, matching event triggers (`issue_label`, `review_requested`, `ci_failed`)
    /// automatically launch runs during the app's sync loop.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_trigger: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Trigger>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub stages: Vec<Stage>,
}

impl Blueprint {
    pub fn stage(&self, id: &str) -> Option<&Stage> {
        self.stages.iter().find(|s| s.id == id)
    }

    pub fn stage_index(&self, id: &str) -> Option<usize> {
        self.stages.iter().position(|s| s.id == id)
    }

    /// True when a transition jumps backward (or self-loops) to an earlier stage.
    pub fn is_loop_edge(&self, from: &str, to: &str) -> bool {
        if to == DONE_STAGE {
            return false;
        }
        match (self.stage_index(from), self.stage_index(to)) {
            (Some(a), Some(b)) => b <= a,
            _ => false,
        }
    }

    pub fn supports_plans(&self) -> bool {
        self.triggers.iter().any(|t| t.kind == TriggerKind::Plan)
    }

    pub fn gate_count(&self) -> usize {
        self.stages.iter().filter(|s| s.gate.is_some() || s.mode == StageMode::Gate).count()
    }

    pub fn semantic_edge_count(&self) -> usize {
        self.stages.iter().flat_map(|s| s.to.iter()).filter(|t| t.when_semantic.is_some()).count()
    }
}

/// Where a blueprint came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlueprintSource {
    BuiltIn,
    Mine { path: PathBuf },
    Team { harness: String, path: String },
}

impl BlueprintSource {
    pub fn badge(&self) -> &'static str {
        match self {
            BlueprintSource::BuiltIn => "Template",
            BlueprintSource::Mine { .. } => "Just me",
            BlueprintSource::Team { .. } => "Team",
        }
    }

    #[allow(dead_code)]
    pub fn is_team(&self) -> bool {
        matches!(self, BlueprintSource::Team { .. })
    }
}

/// A blueprint available to view, edit, or run.
#[derive(Clone, Debug)]
pub struct OfferedBlueprint {
    pub source: BlueprintSource,
    pub blueprint: Blueprint,
    pub yaml: String,
}

/// A checklist item parsed from a harness Plan document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTask {
    pub index: usize,
    pub text: String,
    pub done: bool,
}

/// Extracts Markdown checklist items (`- [ ] ...` / `- [x] ...`) from a Plan
/// document, skipping YAML front matter and fenced code blocks.
pub fn extract_plan_tasks(markdown: &str) -> Vec<PlanTask> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut in_front = lines.first().map(|l| l.trim()) == Some("---");
    let mut in_fence = false;
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if in_front && idx > 0 && trimmed == "---" {
            in_front = false;
            continue;
        }
        if in_front {
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- [").or_else(|| trimmed.strip_prefix("* [")) {
            let (done, text) = if let Some(t) = rest.strip_prefix(" ]") {
                (false, t.trim())
            } else if let Some(t) = rest.strip_prefix("x]").or_else(|| rest.strip_prefix("X]")) {
                (true, t.trim())
            } else {
                continue;
            };
            if !text.is_empty() {
                out.push(PlanTask { index: out.len(), text: text.to_string(), done });
            }
        }
    }
    out
}

/// Marks the specified checklist task indices as checked (`- [x]`) in `markdown`,
/// skipping YAML front matter and fenced code blocks. Returns `Some(updated)` only
/// when at least one unchecked item changed.
pub fn check_off_plan_tasks(markdown: &str, completed_indices: &[usize]) -> Option<String> {
    if completed_indices.is_empty() {
        return None;
    }
    let targets: HashSet<usize> = completed_indices.iter().copied().collect();
    let lines: Vec<&str> = markdown.lines().collect();
    let mut in_front = lines.first().map(|l| l.trim()) == Some("---");
    let mut in_fence = false;
    let mut task_idx = 0usize;
    let mut changed = false;
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if in_front && idx > 0 && trimmed == "---" {
            in_front = false;
            out.push((*line).to_string());
            continue;
        }
        if in_front {
            out.push((*line).to_string());
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push((*line).to_string());
            continue;
        }
        if in_fence {
            out.push((*line).to_string());
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- [").or_else(|| trimmed.strip_prefix("* [")) {
            let is_open = rest.strip_prefix(" ]").is_some_and(|t| !t.trim().is_empty());
            let is_done = rest.strip_prefix("x]").or_else(|| rest.strip_prefix("X]")).is_some_and(|t| !t.trim().is_empty());
            if is_open || is_done {
                if is_open && targets.contains(&task_idx) {
                    out.push(line.replacen("[ ]", "[x]", 1));
                    changed = true;
                } else {
                    out.push((*line).to_string());
                }
                task_idx += 1;
                continue;
            }
        }
        out.push((*line).to_string());
    }
    if !changed {
        return None;
    }
    let mut result = out.join("\n");
    if markdown.ends_with('\n') {
        result.push('\n');
    }
    Some(result)
}

/// Parses a blueprint YAML string, filling in `id` from `fallback_id` (or
/// slugified `name`) when omitted.
pub fn parse_yaml(yaml: &str, fallback_id: Option<&str>) -> Result<Blueprint, String> {
    let mut bp: Blueprint = serde_yaml_ng::from_str(yaml).map_err(|e| format!("Invalid blueprint YAML: {e}"))?;
    if bp.id.trim().is_empty() {
        bp.id = fallback_id.map(slugify).filter(|s| !s.is_empty()).unwrap_or_else(|| slugify(&bp.name));
    }
    if bp.entry.trim().is_empty() {
        if let Some(first) = bp.stages.first() {
            bp.entry = first.id.clone();
        }
    }
    Ok(bp)
}

pub fn to_yaml(bp: &Blueprint) -> Result<String, String> {
    serde_yaml_ng::to_string(bp).map_err(|e| format!("Couldn't encode blueprint YAML: {e}"))
}

/// Validates structural integrity of a blueprint before saving or running.
pub fn validate(bp: &Blueprint) -> Vec<String> {
    let mut errors = Vec::new();
    if bp.name.trim().is_empty() {
        errors.push("Blueprint needs a name.".into());
    }
    if bp.id.trim().is_empty() {
        errors.push("Blueprint needs an id.".into());
    }
    if bp.stages.is_empty() {
        errors.push("Blueprint must define at least one stage.".into());
        return errors;
    }
    let mut seen = HashSet::new();
    for stage in &bp.stages {
        if stage.id.trim().is_empty() {
            errors.push("Every stage needs a non-empty id.".into());
            continue;
        }
        if stage.id == DONE_STAGE {
            errors.push(format!("Stage id '{DONE_STAGE}' is reserved."));
        }
        if !seen.insert(stage.id.as_str()) {
            errors.push(format!("Duplicate stage id '{}'.", stage.id));
        }
        if stage.mode == StageMode::Command && stage.commands.is_empty() {
            errors.push(format!("Command stage '{}' has no commands.", stage.id));
        }
    }
    if !seen.contains(bp.entry.as_str()) {
        errors.push(format!("Entry stage '{}' does not exist.", bp.entry));
    }
    for stage in &bp.stages {
        for edge in &stage.to {
            if edge.stage != DONE_STAGE && !seen.contains(edge.stage.as_str()) {
                errors.push(format!("Stage '{}' transitions to unknown stage '{}'.", stage.id, edge.stage));
            }
        }
    }
    errors
}

/// Path inside a team harness repo for a blueprint.
pub fn harness_path_for(id: &str) -> String {
    format!(".gannin/blueprints/{}.yaml", slugify(id))
}

fn own_dir() -> PathBuf {
    crate::paths::app_dir().join("blueprints")
}

/// Loads all personal blueprints from `~/.gannin/blueprints/*.yaml`.
pub fn load_mine() -> Vec<OfferedBlueprint> {
    let dir = own_dir();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_yaml = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"));
        if !is_yaml || !path.is_file() {
            continue;
        }
        let Ok(yaml) = std::fs::read_to_string(&path) else { continue };
        let stem = path.file_stem().and_then(|s| s.to_str());
        if let Ok(blueprint) = parse_yaml(&yaml, stem) {
            out.push(OfferedBlueprint { source: BlueprintSource::Mine { path }, blueprint, yaml });
        }
    }
    out.sort_by(|a, b| a.blueprint.name.to_lowercase().cmp(&b.blueprint.name.to_lowercase()));
    out
}

/// Loads team blueprints from `.gannin/blueprints/*.yaml` in the harness snapshot.
pub fn load_team(org: &str, harness: Option<&str>) -> Vec<OfferedBlueprint> {
    let snapshots = match harness {
        Some(repo) => crate::harness_git::snapshot(org, repo).into_iter().collect::<Vec<_>>(),
        None => crate::harness_git::snapshots(org),
    };
    let mut out = Vec::new();
    for snap in snapshots {
        for (path, text) in snap.under(".gannin/blueprints/") {
            if !(path.ends_with(".yaml") || path.ends_with(".yml")) {
                continue;
            }
            let stem = Path::new(path).file_stem().and_then(|s| s.to_str());
            if let Ok(blueprint) = parse_yaml(text, stem) {
                out.push(OfferedBlueprint {
                    source: BlueprintSource::Team { harness: snap.repo.clone(), path: path.clone() },
                    blueprint,
                    yaml: text.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.blueprint.name.to_lowercase().cmp(&b.blueprint.name.to_lowercase()));
    out
}

/// All blueprints on offer: team blueprints first, then personal, then built-in templates
/// (skipping built-ins whose id was overridden by team or personal).
pub fn offered(org: Option<&str>, harness: Option<&str>) -> Vec<OfferedBlueprint> {
    let mut out = Vec::new();
    let mut ids = HashSet::new();
    if let Some(org) = org {
        for item in load_team(org, harness) {
            ids.insert(item.blueprint.id.clone());
            out.push(item);
        }
    }
    for item in load_mine() {
        ids.insert(item.blueprint.id.clone());
        out.push(item);
    }
    for bp in built_in_templates() {
        if ids.contains(&bp.id) {
            continue;
        }
        let yaml = to_yaml(&bp).unwrap_or_default();
        out.push(OfferedBlueprint { source: BlueprintSource::BuiltIn, blueprint: bp, yaml });
    }
    out
}

/// Saves a personal blueprint atomically into `~/.gannin/blueprints/<id>.yaml`.
pub fn save_mine(bp: &Blueprint) -> Result<PathBuf, String> {
    let errors = validate(bp);
    if !errors.is_empty() {
        return Err(errors.join(" "));
    }
    let dir = own_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create blueprints folder: {e}"))?;
    let path = dir.join(format!("{}.yaml", slugify(&bp.id)));
    let yaml = to_yaml(bp)?;
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, &yaml).map_err(|e| format!("Couldn't write blueprint: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Couldn't save blueprint: {e}"))?;
    Ok(path)
}

#[allow(dead_code)]
pub fn delete_mine(id: &str) -> std::io::Result<()> {
    let path = own_dir().join(format!("{}.yaml", slugify(id)));
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Built-in starter blueprints so teams can inspect, customize, or run a factory right away.
pub fn built_in_templates() -> Vec<Blueprint> {
    vec![plan_delivery_template(), feature_delivery_template()]
}

pub fn plan_delivery_template() -> Blueprint {
    Blueprint {
        id: "plan-delivery".into(),
        name: "Plan Delivery".into(),
        summary: "Executes a harness Plan checklist step-by-step: scouts context, implements each item, runs checks, reviews locally, and pauses at human gates for risky steps.".into(),
        entry: "scout".into(),
        auto_trigger: false,
        triggers: vec![
            Trigger { kind: TriggerKind::Plan, label: None, cron: None },
            Trigger { kind: TriggerKind::Manual, label: None, cron: None },
        ],
        limits: Limits { max_stage_visits: 4, max_minutes: 180, max_concurrent: 1, max_cost_usd: None },
        stages: vec![
            Stage {
                id: "scout".into(),
                title: Some("Scout & Brief".into()),
                mode: StageMode::Headless,
                worker: Some("scout".into()),
                provider: None,
                model: None,
                prompt: "Read the active plan checklist item, linked requirements, and relevant code in projects/. Produce a concise implementation brief listing files to touch, invariants, and test commands. Do not edit code.".into(),
                commands: Vec::new(),
                inputs: vec!["plan".into(), "task".into()],
                outputs: vec!["brief".into()],
                gate: None,
                to: vec![Transition { stage: "implement".into(), when: None, when_semantic: None, default: true }],
            },
            Stage {
                id: "implement".into(),
                title: Some("Implement Task".into()),
                mode: StageMode::Interactive,
                worker: None,
                provider: None,
                model: None,
                prompt: "Implement the active plan checklist item following the brief. Keep changes focused on this task, add tests, and address any review or verification feedback.".into(),
                commands: Vec::new(),
                inputs: vec!["task".into(), "brief".into(), "review_findings".into(), "verify_log".into()],
                outputs: vec!["changes".into()],
                gate: None,
                to: vec![Transition { stage: "verify".into(), when: None, when_semantic: None, default: true }],
            },
            Stage {
                id: "verify".into(),
                title: Some("Verify Checks".into()),
                mode: StageMode::Command,
                worker: None,
                provider: None,
                model: None,
                prompt: String::new(),
                commands: vec!["git status --short".into()],
                inputs: vec!["changes".into()],
                outputs: vec!["verify_log".into()],
                gate: None,
                to: vec![
                    Transition { stage: "implement".into(), when: Some("exit_code != 0".into()), when_semantic: None, default: false },
                    Transition { stage: "local_review".into(), when: Some("exit_code == 0".into()), when_semantic: None, default: true },
                ],
            },
            Stage {
                id: "local_review".into(),
                title: Some("Local Review".into()),
                mode: StageMode::Headless,
                worker: Some("reviewer".into()),
                provider: None,
                model: None,
                prompt: "Review the diff against the plan task and requirements. Report blockers, majors, and minors as structured findings.".into(),
                commands: Vec::new(),
                inputs: vec!["task".into(), "changes".into()],
                outputs: vec!["review_findings".into()],
                gate: None,
                to: vec![
                    Transition { stage: "implement".into(), when: Some("blockers > 0".into()), when_semantic: None, default: false },
                    Transition {
                        stage: "human_signoff".into(),
                        when: None,
                        when_semantic: Some("The task changes feature gates, migrations, auth, or requires staging verification.".into()),
                        default: false,
                    },
                    Transition { stage: DONE_STAGE.into(), when: None, when_semantic: None, default: true },
                ],
            },
            Stage {
                id: "human_signoff".into(),
                title: Some("Human Sign-off".into()),
                mode: StageMode::Gate,
                worker: None,
                provider: None,
                model: None,
                prompt: String::new(),
                commands: Vec::new(),
                inputs: vec!["task".into(), "review_findings".into()],
                outputs: vec!["signoff".into()],
                gate: Some(Gate {
                    title: "Approve task completion".into(),
                    prompt: "Review the findings or verify in staging before advancing to the next plan item.".into(),
                    when_semantic: None,
                }),
                to: vec![
                    Transition { stage: "implement".into(), when: Some("gate == changes_requested".into()), when_semantic: None, default: false },
                    Transition { stage: DONE_STAGE.into(), when: Some("gate == approved".into()), when_semantic: None, default: true },
                ],
            },
        ],
    }
}

pub fn feature_delivery_template() -> Blueprint {
    Blueprint {
        id: "feature-delivery".into(),
        name: "Feature Delivery".into(),
        summary: "End-to-end issue factory: proposes a plan behind a human approval gate, implements in a session, verifies, reviews, and routes sensitive changes to security sign-off.".into(),
        entry: "plan".into(),
        auto_trigger: false,
        triggers: vec![
            Trigger { kind: TriggerKind::Manual, label: None, cron: None },
            Trigger { kind: TriggerKind::IssueLabel, label: Some("factory:ready".into()), cron: None },
        ],
        limits: Limits { max_stage_visits: 5, max_minutes: 120, max_concurrent: 1, max_cost_usd: None },
        stages: vec![
            Stage {
                id: "plan".into(),
                title: Some("Draft Plan".into()),
                mode: StageMode::Headless,
                worker: Some("planner".into()),
                provider: None,
                model: None,
                prompt: "Read the request and repository context. Propose a concise implementation plan with scope, files to change, and verification checks. Do not edit code.".into(),
                commands: Vec::new(),
                inputs: vec!["request".into()],
                outputs: vec!["plan".into()],
                gate: Some(Gate {
                    title: "Review plan".into(),
                    prompt: "Approve this plan to start implementation, or request changes with feedback.".into(),
                    when_semantic: None,
                }),
                to: vec![
                    Transition { stage: "plan".into(), when: Some("gate == changes_requested".into()), when_semantic: None, default: false },
                    Transition { stage: "implement".into(), when: Some("gate == approved".into()), when_semantic: None, default: true },
                ],
            },
            Stage {
                id: "implement".into(),
                title: Some("Implement".into()),
                mode: StageMode::Interactive,
                worker: None,
                provider: None,
                model: None,
                prompt: "Execute the approved plan cleanly in a worktree and keep commits atomic.".into(),
                commands: Vec::new(),
                inputs: vec!["plan".into(), "review_findings".into()],
                outputs: vec!["diff".into()],
                gate: None,
                to: vec![Transition { stage: "review".into(), when: None, when_semantic: None, default: true }],
            },
            Stage {
                id: "review".into(),
                title: Some("Code Review".into()),
                mode: StageMode::Headless,
                worker: Some("reviewer".into()),
                provider: None,
                model: None,
                prompt: "Review the diff for correctness, regressions, and missing tests.".into(),
                commands: Vec::new(),
                inputs: vec!["plan".into(), "diff".into()],
                outputs: vec!["review_findings".into()],
                gate: None,
                to: vec![
                    Transition { stage: "implement".into(), when: Some("blockers > 0".into()), when_semantic: None, default: false },
                    Transition {
                        stage: "security".into(),
                        when: None,
                        when_semantic: Some("The change modifies authentication, permissions, secrets, or database schemas.".into()),
                        default: false,
                    },
                    Transition { stage: "open_pr".into(), when: None, when_semantic: None, default: true },
                ],
            },
            Stage {
                id: "security".into(),
                title: Some("Security Review".into()),
                mode: StageMode::Headless,
                worker: Some("security".into()),
                provider: None,
                model: None,
                prompt: "Audit the diff for security issues, data exposure, and access control regressions.".into(),
                commands: Vec::new(),
                inputs: vec!["diff".into()],
                outputs: vec!["security_report".into()],
                gate: Some(Gate {
                    title: "Security sign-off".into(),
                    prompt: "Confirm the security review before opening the PR.".into(),
                    when_semantic: None,
                }),
                to: vec![
                    Transition { stage: "implement".into(), when: Some("gate == changes_requested".into()), when_semantic: None, default: false },
                    Transition { stage: "open_pr".into(), when: Some("gate == approved".into()), when_semantic: None, default: true },
                ],
            },
            Stage {
                id: "open_pr".into(),
                title: Some("PR & CI Gate".into()),
                mode: StageMode::Pr,
                worker: None,
                provider: None,
                model: None,
                prompt: "Wait for CI checks to pass, review bots to settle, and PR approval.".into(),
                commands: Vec::new(),
                inputs: vec!["pr_url".into()],
                outputs: vec!["pr_status".into()],
                gate: None,
                to: vec![
                    Transition { stage: "implement".into(), when: Some("ci == failure or review == changes_requested or conflicts == true".into()), when_semantic: None, default: false },
                    Transition { stage: DONE_STAGE.into(), when: Some("ci == success and review == approved".into()), when_semantic: None, default: false },
                ],
            },
        ],
    }
}

pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn title_case(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_templates_round_trip_and_validate() {
        for bp in built_in_templates() {
            assert!(validate(&bp).is_empty(), "template {} should be valid", bp.id);
            let yaml = to_yaml(&bp).expect("serialize yaml");
            let parsed = parse_yaml(&yaml, Some(&bp.id)).expect("parse yaml");
            assert_eq!(parsed, bp);
        }
    }

    #[test]
    fn checks_off_plan_tasks_without_touching_code_fences() {
        let md = "---\ntype: plan\n---\n# Plan\n- [ ] One\n- [ ] Two\n```\n- [ ] Fake\n```\n- [x] Three\n- [ ] Four\n";
        let updated = check_off_plan_tasks(md, &[0, 3]).expect("updated");
        assert!(updated.contains("- [x] One"));
        assert!(updated.contains("- [ ] Two"));
        assert!(updated.contains("- [ ] Fake"));
        assert!(updated.contains("- [x] Four"));
        assert!(check_off_plan_tasks(&updated, &[0, 3]).is_none());
    }

    #[test]
    fn detects_loop_edges() {
        let bp = feature_delivery_template();
        assert!(bp.is_loop_edge("review", "implement"));
        assert!(bp.is_loop_edge("plan", "plan"));
        assert!(!bp.is_loop_edge("plan", "implement"));
        assert!(!bp.is_loop_edge("open_pr", DONE_STAGE));
    }

    #[test]
    fn validates_missing_entry_and_unknown_transition() {
        let bp = Blueprint {
            id: "broken".into(),
            name: "Broken".into(),
            summary: String::new(),
            entry: "missing".into(),
            auto_trigger: false,
            triggers: Vec::new(),
            limits: Limits::default(),
            stages: vec![Stage {
                id: "one".into(),
                mode: StageMode::Command,
                to: vec![Transition { stage: "ghost".into(), ..Default::default() }],
                ..Default::default()
            }],
        };
        let errors = validate(&bp);
        assert!(errors.iter().any(|e| e.contains("no commands")));
        assert!(errors.iter().any(|e| e.contains("Entry stage 'missing'")));
        assert!(errors.iter().any(|e| e.contains("unknown stage 'ghost'")));
    }

    #[test]
    fn extracts_plan_tasks_skipping_front_matter_and_code_blocks() {
        let md = "---\ntype: plan\nsummary: Test\n---\n# Plan\n\n- [x] First done\n- [ ] Second open\n\n```markdown\n- [ ] Ignore inside fence\n```\n\n* [ ] Third open\n";
        let tasks = extract_plan_tasks(md);
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].text, "First done");
        assert!(tasks[0].done);
        assert_eq!(tasks[1].text, "Second open");
        assert!(!tasks[1].done);
        assert_eq!(tasks[2].text, "Third open");
        assert!(!tasks[2].done);
    }
}
