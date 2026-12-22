//! Agents › Blueprints: Factory Blueprints as code (`.gannin/blueprints/*.yaml`).
//!
//! - Visualizes a blueprint's stage graph (forward transitions, loop-back arcs,
//!   Foreman semantic forks, PR gates, and human gates) with both a structured
//!   stage editor and an inline YAML editor.
//! - Launches blueprint runs manually, from an Issue drawer, or directly from a
//!   harness Plan checklist, binding `Interactive` stages to live Gannin sessions
//!   (local or SSH) and looping findings back into the same session.
//! - Surfaces live run timelines, artifacts, Plan task progress (with confirmed
//!   `- [x]` checkoff commits), PR gate polling, and human gate approvals.

use crate::blueprint_run::{self, BlueprintRun, RunSource, RunStatus, TaskStatus};
use crate::blueprints::{self, Blueprint, BlueprintSource, Gate, OfferedBlueprint, Stage, StageMode, Transition, DONE_STAGE};
use crate::charts::Theme;
use crate::harness::{Doc, HarnessKind};
use crate::issues::Tooltip;
use crate::servers::Server;
use crate::workflows::Specialist;
use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, EventEmitter, FontWeight, Hsla, SharedString, Subscription, Window};
use std::collections::HashSet;
use std::path::PathBuf;

/// Actions the Blueprints page asks the workspace shell to perform.
pub enum BlueprintEvent {
    /// Spawn a live interactive coding session bound to `run_id`.
    StartSession {
        run_id: String,
        title: String,
        brief: String,
        prompt: String,
        harness_repo: Option<String>,
        server: Option<Server>,
    },
    /// Inject loop-back findings into an already running linked session.
    SendToSession {
        launch_id: String,
        text: String,
    },
    /// Bring a linked live session tab to the front.
    OpenSession {
        launch_id: String,
    },
}

impl EventEmitter<BlueprintEvent> for BlueprintsPage {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Blueprint,
    Plans,
    Runs,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Blueprint, Tab::Plans, Tab::Runs];

    fn title(self) -> &'static str {
        match self {
            Tab::Blueprint => "Blueprint",
            Tab::Plans => "From Plan",
            Tab::Runs => "Runs",
        }
    }
}

pub struct BlueprintsPage {
    org: Option<String>,
    harness: Option<String>,
    server: Option<Server>,
    tab: Tab,
    offered: Vec<OfferedBlueprint>,
    specialists: Vec<Specialist>,
    selected_id: Option<String>,
    selected_stage: Option<String>,
    editing_yaml: bool,
    yaml_editor: Entity<editor::Editor>,
    request_input: Entity<editor::Editor>,
    gate_note: Entity<editor::Editor>,
    stage_prompt_input: Entity<editor::Editor>,
    stage_cmd_input: Entity<editor::Editor>,
    plans: Vec<Doc>,
    expanded_plans: HashSet<String>,
    runs: Vec<BlueprintRun>,
    selected_run: Option<String>,
    expanded_artifact: Option<String>,
    loading: bool,
    running_step: bool,
    committing: bool,
    note: Option<(String, bool)>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl BlueprintsPage {
    pub fn new(
        org: Option<String>,
        harness: Option<String>,
        server: Option<Server>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let yaml_editor = cx.new(|cx| {
            let mut e = editor::Editor::auto_height(14, 28, window, cx);
            e.set_placeholder_text("Blueprint YAML", window, cx);
            e
        });
        let request_input = cx.new(|cx| {
            let mut e = editor::Editor::single_line(window, cx);
            e.set_placeholder_text("Describe a task or paste an issue link to run this blueprint...", window, cx);
            e
        });
        let gate_note = cx.new(|cx| {
            let mut e = editor::Editor::single_line(window, cx);
            e.set_placeholder_text("Optional note or feedback for the next stage...", window, cx);
            e
        });
        let stage_prompt_input = cx.new(|cx| {
            let mut e = editor::Editor::auto_height(3, 8, window, cx);
            e.set_placeholder_text("Stage instructions for this agent or session...", window, cx);
            e
        });
        let stage_cmd_input = cx.new(|cx| {
            let mut e = editor::Editor::single_line(window, cx);
            e.set_placeholder_text("Shell command (e.g. cargo test)", window, cx);
            e
        });
        let notify = |_: &mut Self, _: Entity<editor::Editor>, event: &editor::EditorEvent, cx: &mut Context<Self>| {
            if matches!(event, editor::EditorEvent::BufferEdited) {
                cx.notify();
            }
        };
        let subscriptions = vec![
            cx.subscribe(&yaml_editor, notify),
            cx.subscribe(&request_input, notify),
            cx.subscribe(&gate_note, notify),
            cx.subscribe(&stage_prompt_input, notify),
            cx.subscribe(&stage_cmd_input, notify),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            org,
            harness,
            server,
            tab: Tab::Blueprint,
            offered: Vec::new(),
            specialists: Vec::new(),
            selected_id: None,
            selected_stage: None,
            editing_yaml: false,
            yaml_editor,
            request_input,
            gate_note,
            stage_prompt_input,
            stage_cmd_input,
            plans: Vec::new(),
            expanded_plans: HashSet::new(),
            runs: Vec::new(),
            selected_run: None,
            expanded_artifact: None,
            loading: true,
            running_step: false,
            committing: false,
            note: None,
            generation: 0,
            _subscriptions: subscriptions,
        };
        page.reload(cx);
        page
    }

    pub fn set_context(
        &mut self,
        org: Option<String>,
        harness: Option<String>,
        server: Option<Server>,
        cx: &mut Context<Self>,
    ) {
        if self.org != org || self.harness != harness || self.server != server {
            self.org = org;
            self.harness = harness;
            self.server = server;
            self.reload(cx);
        }
    }

    /// Opens the Plans tab focused on a specific harness Plan doc (e.g. from a doc drawer).
    pub fn focus_plan(&mut self, doc: &Doc, cx: &mut Context<Self>) {
        self.tab = Tab::Plans;
        self.expanded_plans.insert(doc.path.clone());
        if let Some(plan_bp) = self.offered.iter().find(|o| o.blueprint.supports_plans()) {
            self.selected_id = Some(plan_bp.blueprint.id.clone());
        }
        cx.notify();
    }

    /// Starts a blueprint run directly from a GitHub issue (e.g. from an Issue drawer).
    pub fn start_issue_run(&mut self, issue: &crate::issues::IssueItem, cx: &mut Context<Self>) {
        let bp = self
            .current_offered()
            .filter(|o| !o.blueprint.supports_plans())
            .or_else(|| self.offered.iter().find(|o| !o.blueprint.supports_plans()))
            .or_else(|| self.current_offered())
            .map(|o| o.blueprint.clone())
            .unwrap_or_else(blueprints::feature_delivery_template);
        match blueprint_run::start_issue(
            bp,
            issue.repo.clone(),
            issue.number,
            issue.title.clone(),
            issue.url.clone(),
            String::new(),
            self.org.clone(),
            self.harness.clone(),
            self.workdir(),
            self.server.clone(),
        ) {
            Ok(run) => {
                let run_id = run.id.clone();
                self.selected_run = Some(run_id.clone());
                self.tab = Tab::Runs;
                self.note = None;
                self.advance_run_async(run_id, cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let org = self.org.clone();
        let harness = self.harness.clone();
        let workdir = self.workdir();
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (offered, specialists, plans, runs) = cx
                .background_executor()
                .spawn(async move {
                    let offered = blueprints::offered(org.as_deref(), harness.as_deref());
                    let specialists = crate::workflows::specialists(&workdir);
                    let plans: Vec<Doc> = match org.as_deref() {
                        Some(org) => crate::harness::load(org)
                            .into_iter()
                            .filter(|d| d.kind == HarnessKind::Plans && d.tasks > 0)
                            .collect(),
                        None => Vec::new(),
                    };
                    let runs = blueprint_run::list_runs();
                    (offered, specialists, plans, runs)
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.loading = false;
                page.offered = offered;
                page.specialists = specialists;
                page.plans = plans;
                page.runs = runs;
                if page.selected_id.as_ref().is_none_or(|id| !page.offered.iter().any(|o| &o.blueprint.id == id)) {
                    page.selected_id = page.offered.first().map(|o| o.blueprint.id.clone());
                }
                if page.selected_stage.is_none() {
                    page.selected_stage = page.current_offered().map(|o| o.blueprint.entry.clone());
                }
                if page.selected_run.as_ref().is_none_or(|id| !page.runs.iter().any(|r| &r.id == id)) {
                    page.selected_run = page.runs.first().map(|r| r.id.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn current_offered(&self) -> Option<&OfferedBlueprint> {
        self.selected_id
            .as_deref()
            .and_then(|id| self.offered.iter().find(|o| o.blueprint.id == id))
            .or_else(|| self.offered.first())
    }

    fn current_run(&self) -> Option<&BlueprintRun> {
        self.selected_run
            .as_deref()
            .and_then(|id| self.runs.iter().find(|r| r.id == id))
            .or_else(|| self.runs.first())
    }

    fn workdir(&self) -> PathBuf {
        if let (Some(org), Some(repo)) = (&self.org, &self.harness) {
            let path = crate::launch::harness_path(org, repo);
            if path.exists() || self.server.is_some() {
                return path;
            }
        }
        std::env::current_dir().unwrap_or_else(|_| crate::paths::app_dir())
    }

    fn sync_stage_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stage = self
            .current_offered()
            .and_then(|o| self.selected_stage.as_deref().and_then(|id| o.blueprint.stage(id)).or_else(|| o.blueprint.stages.first()))
            .cloned();
        if let Some(stage) = stage {
            let prompt = stage.prompt;
            let cmd = stage.commands.join(" && ");
            self.stage_prompt_input.update(cx, |e, cx| e.set_text(prompt, window, cx));
            self.stage_cmd_input.update(cx, |e, cx| e.set_text(cmd, window, cx));
        }
    }

    fn select_blueprint(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_id = Some(id);
        self.note = None;
        if let Some(o) = self.current_offered().cloned() {
            self.selected_stage = Some(o.blueprint.entry.clone());
            if self.editing_yaml {
                self.yaml_editor.update(cx, |e, cx| e.set_text(o.yaml, window, cx));
            }
        }
        self.sync_stage_editors(window, cx);
        cx.notify();
    }

    fn select_stage(&mut self, stage_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_stage = Some(stage_id);
        self.sync_stage_editors(window, cx);
        cx.notify();
    }

    /// Applies an edit to the currently selected blueprint and saves it locally
    /// in `~/.gannin/blueprints/<id>.yaml` (cloning a built-in template on first edit).
    fn edit_blueprint(&mut self, mutate: impl FnOnce(&mut Blueprint), cx: &mut Context<Self>) {
        let Some(mut bp) = self.current_offered().map(|o| o.blueprint.clone()) else { return };
        mutate(&mut bp);
        match blueprints::save_mine(&bp) {
            Ok(_) => {
                self.selected_id = Some(bp.id.clone());
                self.note = None;
                self.reload(cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn add_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.current_offered().map(|o| o.blueprint.stages.len()).unwrap_or(0) + 1;
        let new_id = format!("stage_{count}");
        let new_id_clone = new_id.clone();
        self.edit_blueprint(
            move |bp| {
                bp.stages.push(Stage {
                    id: new_id_clone.clone(),
                    title: Some(format!("Stage {count}")),
                    mode: StageMode::Headless,
                    worker: None,
                    provider: None,
                    model: None,
                    prompt: "Describe what this stage should do.".into(),
                    commands: Vec::new(),
                    inputs: Vec::new(),
                    outputs: vec![format!("{new_id_clone}_output")],
                    gate: None,
                    to: vec![Transition { stage: DONE_STAGE.into(), when: None, when_semantic: None, default: true }],
                });
            },
            cx,
        );
        self.selected_stage = Some(new_id);
        self.sync_stage_editors(window, cx);
    }

    fn remove_stage(&mut self, stage_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_blueprint(
            move |bp| {
                if bp.stages.len() <= 1 {
                    return;
                }
                bp.stages.retain(|s| s.id != stage_id);
                if bp.entry == stage_id {
                    if let Some(first) = bp.stages.first() {
                        bp.entry = first.id.clone();
                    }
                }
                for stage in &mut bp.stages {
                    stage.to.retain(|t| t.stage != stage_id);
                }
            },
            cx,
        );
        self.selected_stage = self.current_offered().map(|o| o.blueprint.entry.clone());
        self.sync_stage_editors(window, cx);
    }

    fn toggle_yaml_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_yaml = !self.editing_yaml;
        if self.editing_yaml {
            if let Some(o) = self.current_offered().cloned() {
                self.yaml_editor.update(cx, |e, cx| e.set_text(o.yaml, window, cx));
            }
        } else {
            self.sync_stage_editors(window, cx);
        }
        cx.notify();
    }

    fn new_blueprint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut bp = blueprints::feature_delivery_template();
        bp.id = format!("custom-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
        bp.name = "Custom Factory".into();
        let yaml = blueprints::to_yaml(&bp).unwrap_or_default();
        self.editing_yaml = true;
        self.tab = Tab::Blueprint;
        self.yaml_editor.update(cx, |e, cx| e.set_text(yaml, window, cx));
        self.note = Some(("Draft loaded in YAML editor — save locally or commit to harness when ready.".into(), false));
        cx.notify();
    }

    fn save_yaml_locally(&mut self, cx: &mut Context<Self>) {
        let yaml = self.yaml_editor.read(cx).text(cx);
        let fallback = self.selected_id.clone();
        match blueprints::parse_yaml(&yaml, fallback.as_deref()) {
            Ok(bp) => match blueprints::save_mine(&bp) {
                Ok(path) => {
                    self.selected_id = Some(bp.id.clone());
                    self.selected_stage = Some(bp.entry.clone());
                    self.note = Some((format!("Saved {} to {}.", bp.name, path.display()), false));
                    self.reload(cx);
                }
                Err(err) => {
                    self.note = Some((err, true));
                    cx.notify();
                }
            },
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn commit_to_harness(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else {
            self.note = Some(("Pick a project harness first before committing a team blueprint.".into(), true));
            cx.notify();
            return;
        };
        let (bp, yaml) = if self.editing_yaml {
            let raw = self.yaml_editor.read(cx).text(cx);
            match blueprints::parse_yaml(&raw, self.selected_id.as_deref()) {
                Ok(bp) => {
                    let errors = blueprints::validate(&bp);
                    if !errors.is_empty() {
                        self.note = Some((errors.join(" "), true));
                        cx.notify();
                        return;
                    }
                    let encoded = blueprints::to_yaml(&bp).unwrap_or(raw);
                    (bp, encoded)
                }
                Err(err) => {
                    self.note = Some((err, true));
                    cx.notify();
                    return;
                }
            }
        } else {
            let Some(o) = self.current_offered() else { return };
            (o.blueprint.clone(), o.yaml.clone())
        };
        let path = blueprints::harness_path_for(&bp.id);
        let detail = format!("Commits {path} to {harness} so everyone on the team gets the \"{}\" blueprint.", bp.name);
        let answer = window.prompt(gpui::PromptLevel::Info, "Commit blueprint to harness?", Some(&detail), &["Commit", "Cancel"], cx);
        let headline = format!("Update blueprint {}", bp.name);
        let bp_id = bp.id.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.committing = true;
                page.note = None;
                cx.notify();
            });
            let committed = cx
                .background_executor()
                .spawn({
                    let (harness, path, headline, yaml, org) = (harness.clone(), path.clone(), headline.clone(), yaml.clone(), org.clone());
                    async move {
                        let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
                        let result = crate::review_record::commit_file(&token, &harness, &path, &headline, &|_| Some(yaml.clone()));
                        crate::harness_git::refetch(&org, &harness);
                        result
                    }
                })
                .await;
            let _ = cx.update_window(window_handle, |_, _, cx| {
                let _ = this.update(cx, |page, cx| {
                    page.committing = false;
                    match committed {
                        Ok(Some(pull)) => page.note = Some((format!("{harness} requires PRs, so the blueprint is in: {pull}"), false)),
                        Ok(None) => {
                            page.selected_id = Some(bp_id.clone());
                            page.note = Some((format!("Committed {path} to {harness}."), false));
                        }
                        Err(err) => page.note = Some((format!("Couldn't commit blueprint: {err}"), true)),
                    }
                    page.reload(cx);
                });
            });
        })
        .detach();
    }

    fn commit_plan_checkoffs(&mut self, run_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.runs.iter().find(|r| r.id == run_id).cloned() else { return };
        let count = run.completed_plan_indices().len();
        let detail = format!("Commits {count} checked-off `- [x]` task{} in the harness Plan document on GitHub.", if count == 1 { "" } else { "s" });
        let answer = window.prompt(gpui::PromptLevel::Info, "Check off completed tasks in harness?", Some(&detail), &["Commit", "Cancel"], cx);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let committed = cx
                .background_executor()
                .spawn(async move {
                    let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
                    blueprint_run::commit_plan_checkoff(&run_id, &token)
                })
                .await;
            let _ = cx.update_window(window_handle, |_, _, cx| {
                let _ = this.update(cx, |page, cx| {
                    match committed {
                        Ok(Some(pull)) => page.note = Some((format!("Plan checkoffs opened in PR: {pull}"), false)),
                        Ok(None) => page.note = Some(("Committed plan checkoffs to harness.".into(), false)),
                        Err(err) => page.note = Some((format!("Couldn't commit checkoffs: {err}"), true)),
                    }
                    page.reload(cx);
                });
            });
        })
        .detach();
    }

    fn run_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bp) = self.current_offered().map(|o| o.blueprint.clone()) else { return };
        let request = self.request_input.read(cx).text(cx).trim().to_string();
        if request.is_empty() {
            self.note = Some(("Enter a short task description to run this blueprint.".into(), true));
            cx.notify();
            return;
        }
        match blueprint_run::start_manual(bp, request, self.org.clone(), self.harness.clone(), self.workdir(), self.server.clone()) {
            Ok(run) => {
                let run_id = run.id.clone();
                self.request_input.update(cx, |e, cx| e.set_text("", window, cx));
                self.selected_run = Some(run_id.clone());
                self.tab = Tab::Runs;
                self.note = None;
                self.advance_run_async(run_id, cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn run_plan(&mut self, doc: Doc, cx: &mut Context<Self>) {
        let bp = self
            .current_offered()
            .filter(|o| o.blueprint.supports_plans())
            .or_else(|| self.offered.iter().find(|o| o.blueprint.supports_plans()))
            .or_else(|| self.current_offered())
            .map(|o| o.blueprint.clone());
        let Some(bp) = bp else { return };
        let harness = if !doc.harness.is_empty() { Some(doc.harness.clone()) } else { self.harness.clone() };
        let workdir = match (&self.org, &harness) {
            (Some(org), Some(repo)) => {
                let p = crate::launch::harness_path(org, repo);
                if p.exists() || self.server.is_some() { p } else { self.workdir() }
            }
            _ => self.workdir(),
        };
        match blueprint_run::start_plan(bp, doc.path, doc.title, doc.text, self.org.clone(), harness, workdir, self.server.clone()) {
            Ok(run) => {
                let run_id = run.id.clone();
                self.selected_run = Some(run_id.clone());
                self.tab = Tab::Runs;
                self.note = None;
                self.advance_run_async(run_id, cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn spawn_or_tell_session(&mut self, run: &BlueprintRun, cx: &mut Context<Self>) {
        if let Some((launch_id, text)) = blueprint_run::take_pending_session_message(&run.id) {
            cx.emit(BlueprintEvent::SendToSession { launch_id, text });
            return;
        }
        if let Some(launch_id) = &run.session_launch_id {
            cx.emit(BlueprintEvent::OpenSession { launch_id: launch_id.clone() });
            return;
        }
        let stage_title = run.blueprint.stage(&run.current_stage).map(Stage::display_title).unwrap_or_else(|| run.current_stage.clone());
        let title = format!("{}: {}", run.source.title(), stage_title);
        let brief = run.session_brief.clone().unwrap_or_default();
        let prompt = format!(
            "You are executing stage \"{stage_title}\" of blueprint \"{}\". Follow the brief carefully and implement the changes.",
            run.blueprint.name
        );
        cx.emit(BlueprintEvent::StartSession {
            run_id: run.id.clone(),
            title,
            brief,
            prompt,
            harness_repo: run.harness_repo.clone(),
            server: run.server.clone(),
        });
    }

    fn advance_run_async(&mut self, run_id: String, cx: &mut Context<Self>) {
        self.running_step = true;
        self.runs = blueprint_run::list_runs();
        cx.notify();
        let watch_id = run_id.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { blueprint_run::advance_until_pause(&run_id) }).await;
            let _ = this.update(cx, |page, cx| {
                page.running_step = false;
                page.runs = blueprint_run::list_runs();
                match outcome {
                    Ok(run) if run.status == RunStatus::WaitingOnSession => {
                        // Automatically deliver loop-back findings into an already linked session.
                        if let Some((launch_id, text)) = blueprint_run::take_pending_session_message(&watch_id) {
                            cx.emit(BlueprintEvent::SendToSession { launch_id, text });
                            page.runs = blueprint_run::list_runs();
                        }
                    }
                    Err(err) => page.note = Some((err, true)),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn poll_prs_async(&mut self, cx: &mut Context<Self>) {
        self.running_step = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let changed = cx.background_executor().spawn(async move { blueprint_run::poll_pr_runs() }).await;
            let _ = this.update(cx, |page, cx| {
                page.running_step = false;
                page.runs = blueprint_run::list_runs();
                for run_id in changed {
                    if let Some((launch_id, text)) = blueprint_run::take_pending_session_message(&run_id) {
                        cx.emit(BlueprintEvent::SendToSession { launch_id, text });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decide_gate(&mut self, run_id: String, approved: bool, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.gate_note.read(cx).text(cx).trim().to_string();
        let note_opt = (!note.is_empty()).then_some(note.as_str());
        match blueprint_run::decide_gate(&run_id, approved, note_opt) {
            Ok(_) => {
                self.gate_note.update(cx, |e, cx| e.set_text("", window, cx));
                self.note = None;
                self.advance_run_async(run_id, cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn complete_interactive(&mut self, run_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.gate_note.read(cx).text(cx).trim().to_string();
        let note_opt = (!note.is_empty()).then_some(note.as_str());
        match blueprint_run::complete_interactive_stage(&run_id, note_opt) {
            Ok(_) => {
                self.gate_note.update(cx, |e, cx| e.set_text("", window, cx));
                self.note = None;
                self.advance_run_async(run_id, cx);
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn skip_task(&mut self, run_id: String, task_index: usize, cx: &mut Context<Self>) {
        match blueprint_run::skip_plan_task(&run_id, task_index) {
            Ok(run) => {
                self.runs = blueprint_run::list_runs();
                if run.status == RunStatus::Running {
                    self.advance_run_async(run_id, cx);
                } else {
                    cx.notify();
                }
            }
            Err(err) => {
                self.note = Some((err, true));
                cx.notify();
            }
        }
    }

    fn cancel_run(&mut self, run_id: String, cx: &mut Context<Self>) {
        let _ = blueprint_run::cancel_run(&run_id);
        self.runs = blueprint_run::list_runs();
        cx.notify();
    }

    // MARK: - Pieces

    fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, primary: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(gpui::ElementId::Name(id.into()))
            .flex_none()
            .px_2p5()
            .py_0p5()
            .rounded_md()
            .border_1()
            .text_sm()
            .cursor_pointer()
            .map(|d| {
                if primary {
                    d.bg(theme.selected).border_color(theme.selected).text_color(theme.on_selected)
                } else {
                    d.border_color(theme.border).hover(|s| s.bg(theme.row_selected))
                }
            })
            .child(label.into())
    }

    fn pill(label: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
        div()
            .flex_none()
            .px_1p5()
            .py_0p5()
            .rounded_full()
            .text_xs()
            .bg(color.opacity(0.15))
            .text_color(color)
            .child(label.into())
    }

    fn mode_color(mode: StageMode, theme: &Theme) -> Hsla {
        match mode {
            StageMode::Headless => theme.blue(),
            StageMode::Interactive => theme.good(),
            StageMode::Command => theme.neutral(),
            StageMode::Pr => theme.blue(),
            StageMode::Gate => theme.orange(),
        }
    }

    fn status_color(status: RunStatus, theme: &Theme) -> Hsla {
        match status {
            RunStatus::Running => theme.blue(),
            RunStatus::WaitingAtGate | RunStatus::WaitingOnSession | RunStatus::WaitingOnPr => theme.orange(),
            RunStatus::Done => theme.good(),
            RunStatus::Failed => theme.critical(),
            RunStatus::Cancelled => theme.neutral(),
        }
    }

    fn task_color(status: TaskStatus, theme: &Theme) -> Hsla {
        match status {
            TaskStatus::Done => theme.good(),
            TaskStatus::Running => theme.blue(),
            TaskStatus::WaitingAtGate => theme.orange(),
            TaskStatus::Failed => theme.critical(),
            TaskStatus::Pending | TaskStatus::Skipped => theme.neutral(),
        }
    }

    fn sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(236.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child("Blueprints"))
                    .child(
                        Self::button("bp-new", "+ New", false, theme)
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Draft a new Factory Blueprint in YAML".into())).into())
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.new_blueprint(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("bp-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(self.offered.iter().enumerate().map(|(i, item)| {
                        let selected = self.current_offered().is_some_and(|c| c.blueprint.id == item.blueprint.id);
                        let id = item.blueprint.id.clone();
                        let badge_color = match &item.source {
                            BlueprintSource::Team { .. } => theme.blue(),
                            BlueprintSource::Mine { .. } => theme.good(),
                            BlueprintSource::BuiltIn => theme.neutral(),
                        };
                        let gates = item.blueprint.gate_count();
                        let meta = format!(
                            "{} stage{}{}{}",
                            item.blueprint.stages.len(),
                            if item.blueprint.stages.len() == 1 { "" } else { "s" },
                            if gates > 0 { format!(" · {gates} gate{}", if gates == 1 { "" } else { "s" }) } else { String::new() },
                            if item.blueprint.auto_trigger { " · auto" } else { "" }
                        );
                        div()
                            .id(("bp-item", i))
                            .px_2p5()
                            .py_2()
                            .rounded_md()
                            .cursor_pointer()
                            .when(selected, |d| d.bg(theme.row_selected))
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.select_blueprint(id.clone(), window, cx)))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(item.blueprint.name.clone()))
                                    .child(Self::pill(item.source.badge(), badge_color)),
                            )
                            .child(div().text_xs().text_color(theme.secondary).child(meta))
                    })),
            )
    }

    fn blueprint_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(offered) = self.current_offered() else {
            return div().p_6().text_sm().text_color(theme.secondary).child("No blueprints loaded yet.").into_any_element();
        };
        let bp = offered.blueprint.clone();
        let selected_stage = self
            .selected_stage
            .as_deref()
            .and_then(|id| bp.stage(id))
            .or_else(|| bp.stages.first())
            .cloned();

        let auto_on = bp.auto_trigger;
        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_lg().font_weight(FontWeight::SEMIBOLD).child(bp.name.clone()))
                    .child(
                        Self::button("bp-auto-trigger", if auto_on { "Auto-trigger: On" } else { "Auto-trigger: Off" }, auto_on, theme)
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Automatically launch runs on matching labels, review requests, or CI failures during sync".into())).into())
                            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                page.edit_blueprint(|b| b.auto_trigger = !b.auto_trigger, cx);
                            })),
                    )
                    .child(
                        Self::button("bp-yaml-toggle", if self.editing_yaml { "View Graph" } else { "Edit YAML" }, self.editing_yaml, theme)
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.toggle_yaml_editor(window, cx))),
                    )
                    .child(
                        Self::button("bp-commit", if self.committing { "Committing" } else { "Commit to Harness" }, false, theme)
                            .when(self.harness.is_none() || self.committing, |d| d.opacity(0.5))
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                if page.harness.is_some() && !page.committing {
                                    page.commit_to_harness(window, cx);
                                }
                            })),
                    ),
            )
            .when(!bp.summary.is_empty(), |d| d.child(div().text_sm().text_color(theme.secondary).child(bp.summary.clone())))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .children(bp.triggers.iter().map(|t| Self::pill(t.describe(), theme.blue())))
                    .child(Self::pill(format!("max {} visits", bp.limits.max_stage_visits), theme.neutral()))
                    .child(Self::pill(format!("{}m cap", bp.limits.max_minutes), theme.neutral()))
                    .when(bp.limits.max_concurrent > 1, |d| d.child(Self::pill(format!("{}x waves", bp.limits.max_concurrent), theme.good())))
                    .when_some(bp.limits.max_cost_usd, |d, usd| d.child(Self::pill(format!("${usd:.2} cap"), theme.neutral())))
                    .when(bp.semantic_edge_count() > 0, |d| d.child(Self::pill("Foreman routing", theme.orange()))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(theme.tile)
                            .border_1()
                            .border_color(theme.border)
                            .child(self.request_input.clone()),
                    )
                    .child(
                        Self::button("bp-run-manual", "Run Blueprint", true, theme)
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.run_manual(window, cx))),
                    ),
            );

        if self.editing_yaml {
            let live_text = self.yaml_editor.read(cx).text(cx);
            let live_errors: Vec<String> = match blueprints::parse_yaml(&live_text, self.selected_id.as_deref()) {
                Ok(parsed) => blueprints::validate(&parsed),
                Err(err) => vec![err],
            };
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .p_2()
                                .rounded_lg()
                                .bg(theme.tile)
                                .border_1()
                                .border_color(theme.border)
                                .child(self.yaml_editor.clone()),
                        )
                        .when(!live_errors.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .p_2()
                                    .rounded_md()
                                    .bg(theme.critical().opacity(0.1))
                                    .children(live_errors.into_iter().map(|e| div().text_xs().text_color(theme.critical()).child(e))),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    Self::button("bp-save-mine", "Save Locally", true, theme)
                                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.save_yaml_locally(cx))),
                                )
                                .child(div().text_xs().text_color(theme.secondary).child("Saved in ~/.gannin/blueprints/<id>.yaml (or commit to share in .gannin/blueprints/).")),
                        ),
                )
                .into_any_element();
        }

        let inspector = selected_stage.as_ref().map(|stage| self.stage_inspector(&bp, stage, theme, cx));

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_5()
                    .child(
                        div()
                            .w(px(340.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.secondary)
                                    .child("STAGE GRAPH · BRANCHES & LOOPS"),
                            )
                            .child(self.stage_graph(&bp, selected_stage.as_ref(), theme, cx)),
                    )
                    .when_some(inspector, |d, panel| d.child(div().flex_1().min_w_0().child(panel))),
            )
            .into_any_element()
    }

    fn stage_graph(&self, bp: &Blueprint, selected_stage: Option<&Stage>, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .children(bp.stages.iter().enumerate().map(|(i, stage)| {
                let selected = selected_stage.is_some_and(|s| s.id == stage.id);
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .when(i > 0, |d| d.child(Self::stage_connector(theme)))
                    .child(self.stage_card(bp, i, stage, selected, theme, cx))
            }))
            .child(
                div()
                    .pt_3()
                    .w_full()
                    .child(
                        Self::button("bp-add-stage", "+ Stage", false, theme)
                            .w_full()
                            .py_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.add_stage(window, cx))),
                    ),
            )
    }

    fn stage_connector(theme: &Theme) -> impl IntoElement {
        div()
            .h(px(22.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(div().w(px(1.5)).h(px(10.)).bg(theme.border))
            .child(div().text_xs().line_height(px(12.)).text_color(theme.tertiary).child("↓"))
    }

    fn stage_card(
        &self,
        bp: &Blueprint,
        index: usize,
        stage: &Stage,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_entry = stage.id == bp.entry;
        let sid = stage.id.clone();
        let mode_color = Self::mode_color(stage.mode, theme);
        let has_loop = stage.to.iter().any(|e| bp.is_loop_edge(&stage.id, &e.stage));

        div()
            .id(("stage-card", index))
            .w_full()
            .min_h(px(92.))
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(if selected { theme.selected } else { theme.border })
            .bg(if selected { theme.row_selected } else { theme.tile })
            .cursor_pointer()
            .hover(|s| s.bg(theme.row_selected))
            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.select_stage(sid.clone(), window, cx)))
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .w(px(20.))
                            .h(px(20.))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected { theme.selected } else { theme.border })
                            .bg(if selected { theme.selected } else { theme.grid })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if selected { theme.on_selected } else { theme.fg })
                            .child(format!("{}", index + 1)),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(stage.display_title()))
                    .when(is_entry, |d| d.child(Self::pill("Entry", theme.good()))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(Self::pill(stage.mode.label(), mode_color))
                    .when_some(stage.worker.clone(), |d, w| d.child(Self::pill(w, theme.neutral())))
                    .when(stage.gate.is_some() && stage.mode != StageMode::Gate, |d| d.child(Self::pill("Gate", theme.orange())))
                    .when(stage.has_semantic_routing(), |d| d.child(Self::pill("⑂ Foreman", theme.orange())))
                    .when(has_loop, |d| d.child(Self::pill("↺ Loop", theme.orange()))),
            )
            .when(!stage.to.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .pt_1p5()
                        .border_t_1()
                        .border_color(theme.border)
                        .children(stage.to.iter().map(|edge| {
                            let is_loop = bp.is_loop_edge(&stage.id, &edge.stage);
                            let arrow = if is_loop {
                                "↺"
                            } else if edge.when_semantic.is_some() {
                                "⑂"
                            } else {
                                "↓"
                            };
                            let target = if edge.stage == DONE_STAGE { "Done ✓".to_string() } else { edge.stage.clone() };
                            let color = if is_loop || edge.when_semantic.is_some() { theme.orange() } else { theme.secondary };
                            div()
                                .text_xs()
                                .text_color(color)
                                .truncate()
                                .child(format!("{arrow} {target} ({})", edge.condition_label()))
                        })),
                )
            })
    }

    fn stage_inspector(&self, bp: &Blueprint, stage: &Stage, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let stage_id = stage.id.clone();
        let can_remove = bp.stages.len() > 1;
        let has_gate = stage.gate.is_some();
        let sid_gate = stage_id.clone();
        let sid_remove = stage_id.clone();
        let sid_save_text = stage_id.clone();
        let sid_clear_worker = stage_id.clone();
        let is_cmd = stage.mode == StageMode::Command;

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(stage.display_title()))
                    .child(div().flex_1().text_xs().text_color(theme.tertiary).child(format!("id: {}", stage.id)))
                    .child(
                        Self::button("stage-toggle-gate", if has_gate { "Gate: On" } else { "+ Human Gate" }, has_gate, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            let sid = sid_gate.clone();
                            page.edit_blueprint(
                                move |b| {
                                    if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                        if s.gate.is_some() {
                                            s.gate = None;
                                        } else {
                                            s.gate = Some(Gate {
                                                title: format!("Approve {}", s.display_title()),
                                                prompt: "Approve to continue, or request changes with feedback.".into(),
                                                when_semantic: None,
                                            });
                                        }
                                    }
                                },
                                cx,
                            );
                        })),
                    )
                    .when(can_remove, |d| {
                        d.child(
                            Self::button("stage-remove", "Remove", false, theme)
                                .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.remove_stage(sid_remove.clone(), window, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(div().text_xs().text_color(theme.secondary).child("Mode:"))
                    .children(StageMode::ALL.into_iter().map(|mode| {
                        let on = stage.mode == mode;
                        let sid = stage_id.clone();
                        Self::button(format!("mode-{}", mode.label()), mode.label(), on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            let sid = sid.clone();
                            page.edit_blueprint(
                                move |b| {
                                    if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                        s.mode = mode;
                                        if mode == StageMode::Command && s.commands.is_empty() {
                                            s.commands.push("git status --short".into());
                                        }
                                    }
                                },
                                cx,
                            );
                        }))
                    })),
            )
            .when(matches!(stage.mode, StageMode::Headless | StageMode::Interactive), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_xs().text_color(theme.secondary).child("Worker:"))
                        .child(
                            Self::button("worker-none", "Default agent", stage.worker.is_none(), theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let sid = sid_clear_worker.clone();
                                page.edit_blueprint(
                                    move |b| {
                                        if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                            s.worker = None;
                                        }
                                    },
                                    cx,
                                );
                            })),
                        )
                        .children(self.specialists.iter().enumerate().map(|(i, spec)| {
                            let on = stage.worker.as_deref().is_some_and(|w| w.eq_ignore_ascii_case(&spec.name));
                            let sid = stage_id.clone();
                            let wname = spec.name.clone();
                            Self::button(format!("worker-{i}"), spec.title.clone(), on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let (sid, wname) = (sid.clone(), wname.clone());
                                page.edit_blueprint(
                                    move |b| {
                                        if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                            s.worker = Some(wname);
                                        }
                                    },
                                    cx,
                                );
                            }))
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(if is_cmd { "COMMANDS (separated by &&)" } else { "STAGE PROMPT" }))
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme.tile)
                            .border_1()
                            .border_color(theme.border)
                            .child(if is_cmd { self.stage_cmd_input.clone() } else { self.stage_prompt_input.clone() }),
                    )
                    .child(
                        div().flex().flex_row().items_center().gap_2().child(
                            Self::button("stage-apply-text", "Apply to Stage", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let sid = sid_save_text.clone();
                                if is_cmd {
                                    let raw = page.stage_cmd_input.read(cx).text(cx);
                                    let cmds: Vec<String> = raw.split("&&").map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
                                    page.edit_blueprint(
                                        move |b| {
                                            if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                                s.commands = cmds;
                                            }
                                        },
                                        cx,
                                    );
                                } else {
                                    let text = page.stage_prompt_input.read(cx).text(cx);
                                    page.edit_blueprint(
                                        move |b| {
                                            if let Some(s) = b.stages.iter_mut().find(|s| s.id == sid) {
                                                s.prompt = text;
                                            }
                                        },
                                        cx,
                                    );
                                }
                            })),
                        ),
                    ),
            )
            .when(!stage.inputs.is_empty() || !stage.outputs.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_4()
                        .when(!stage.inputs.is_empty(), |d| {
                            d.child(div().text_xs().text_color(theme.secondary).child(format!("Inputs: {}", stage.inputs.join(", "))))
                        })
                        .when(!stage.outputs.is_empty(), |d| {
                            d.child(div().text_xs().text_color(theme.secondary).child(format!("Outputs: {}", stage.outputs.join(", "))))
                        }),
                )
            })
            .when_some(stage.gate.clone(), |d, gate| {
                d.child(
                    div()
                        .p_2p5()
                        .rounded_md()
                        .bg(theme.orange().opacity(0.1))
                        .border_1()
                        .border_color(theme.orange().opacity(0.35))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.orange()).child(format!("HUMAN GATE · {}", gate.title)))
                        .when(!gate.prompt.is_empty(), |d| d.child(div().text_sm().child(gate.prompt)))
                        .when_some(gate.when_semantic, |d, sem| d.child(div().text_xs().text_color(theme.secondary).child(format!("Pauses when (Foreman): {sem}")))),
                )
            })
            .when(!stage.to.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child("TRANSITIONS"))
                        .children(stage.to.iter().map(|edge| {
                            let is_loop = bp.is_loop_edge(&stage.id, &edge.stage);
                            let target = if edge.stage == DONE_STAGE { "Done".to_string() } else { edge.stage.clone() };
                            let kind = if is_loop {
                                ("↺ Loop", theme.orange())
                            } else if edge.when_semantic.is_some() {
                                ("⑂ Foreman", theme.orange())
                            } else if edge.when.is_some() {
                                ("Rule", theme.blue())
                            } else {
                                ("Default", theme.neutral())
                            };
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .child(Self::pill(kind.0, kind.1))
                                .child(div().font_weight(FontWeight::MEDIUM).child(format!("→ {target}")))
                                .child(div().text_color(theme.secondary).child(edge.condition_label()))
                        })),
                )
            })
    }

    fn plans_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let bp_name = self
            .current_offered()
            .filter(|o| o.blueprint.supports_plans())
            .or_else(|| self.offered.iter().find(|o| o.blueprint.supports_plans()))
            .or_else(|| self.current_offered())
            .map(|o| o.blueprint.name.clone())
            .unwrap_or_else(|| "Plan Delivery".into());

        if self.plans.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Run a Blueprint from a Plan"))
                .child(div().text_sm().text_color(theme.secondary).child("No harness plans with checklist items (`- [ ] ...`) were found for this org yet."))
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(format!("Plans & Checklists · {}", self.plans.len())))
                    .child(div().text_sm().text_color(theme.secondary).child(format!(
                        "Execute any plan checklist item-by-item through \"{bp_name}\", pausing at human gates and surfacing approvals in Marra."
                    ))),
            )
            .children(self.plans.iter().enumerate().map(|(i, doc)| {
                let expanded = self.expanded_plans.contains(&doc.path);
                let tasks = blueprints::extract_plan_tasks(&doc.text);
                let toggle_path = doc.path.clone();
                let run_doc = doc.clone();
                div()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("plan-row", i))
                            .px_3p5()
                            .py_2p5()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                if !page.expanded_plans.remove(&toggle_path) {
                                    page.expanded_plans.insert(toggle_path.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(doc.title.clone()))
                                    .child(div().text_xs().text_color(theme.secondary).truncate().child(doc.path.clone())),
                            )
                            .child(Self::pill(format!("{}/{}", doc.tasks_done, doc.tasks), if doc.tasks_done == doc.tasks { theme.good() } else { theme.blue() }))
                            .child(
                                Self::button(format!("run-plan-{i}"), format!("Run ({bp_name})"), true, theme)
                                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        page.run_plan(run_doc.clone(), cx);
                                    })),
                            ),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .px_4()
                                .py_2p5()
                                .bg(theme.tile)
                                .border_t_1()
                                .border_color(theme.border)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(tasks.into_iter().map(|t| {
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_start()
                                        .gap_2()
                                        .text_xs()
                                        .child(div().flex_none().text_color(if t.done { theme.good() } else { theme.tertiary }).child(if t.done { "☑" } else { "☐" }))
                                        .child(div().flex_1().text_color(if t.done { theme.secondary } else { theme.fg }).child(t.text))
                                })),
                        )
                    })
            }))
            .into_any_element()
    }

    fn runs_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if self.runs.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Blueprint Runs"))
                .child(div().text_sm().text_color(theme.secondary).child("No runs yet. Start one from the Blueprint tab, From Plan, or an Issue drawer."))
                .into_any_element();
        }
        let selected = self.current_run().cloned();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .children(self.runs.iter().enumerate().map(|(i, run)| {
                        let is_sel = selected.as_ref().is_some_and(|r| r.id == run.id);
                        let id = run.id.clone();
                        let prog = run.plan_progress().map(|(d, t)| format!(" · {d}/{t}")).unwrap_or_default();
                        div()
                            .id(("run-chip", i))
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .border_1()
                            .border_color(if is_sel { theme.selected } else { theme.border })
                            .bg(if is_sel { theme.row_selected } else { theme.tile })
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.selected_run = Some(id.clone());
                                page.expanded_artifact = None;
                                cx.notify();
                            }))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(Self::pill(run.status.label(), Self::status_color(run.status, theme)))
                            .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(format!("{}: {}{prog}", run.blueprint.name, run.source.title())))
                    })),
            )
            .when_some(selected, |d, run| d.child(self.run_detail(&run, theme, cx)))
            .into_any_element()
    }

    fn run_detail(&self, run: &BlueprintRun, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let run_id_approve = run.id.clone();
        let run_id_reject = run.id.clone();
        let run_id_done = run.id.clone();
        let run_id_cancel = run.id.clone();
        let run_id_resume = run.id.clone();
        let run_id_checkoff = run.id.clone();
        let run_for_session = run.clone();
        let has_session = run.session_launch_id.is_some();
        let has_checkoffs = !run.completed_plan_indices().is_empty() && run.harness_repo.is_some();
        let where_label = run
            .server
            .as_ref()
            .map(|s| format!("on {}", s.name()))
            .unwrap_or_else(|| "local".into());

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pb_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(run.source.title()))
                                    .child(Self::pill(run.status.label(), Self::status_color(run.status, theme)))
                                    .child(Self::pill(where_label, theme.neutral())),
                            )
                            .child(div().text_xs().text_color(theme.secondary).child(format!("Blueprint: {} · Current stage: {} · Run {}", run.blueprint.name, run.current_stage, run.id))),
                    )
                    .when(has_checkoffs, |d| {
                        d.child(
                            Self::button("run-checkoff", "Commit Checkoffs", false, theme)
                                .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.commit_plan_checkoffs(run_id_checkoff.clone(), window, cx))),
                        )
                    })
                    .when(run.status == RunStatus::Running && !self.running_step, |d| {
                        d.child(
                            Self::button("run-resume", "Resume", true, theme)
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.advance_run_async(run_id_resume.clone(), cx))),
                        )
                    })
                    .when(!run.status.is_terminal(), |d| {
                        d.child(
                            Self::button("run-cancel", "Cancel", false, theme)
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.cancel_run(run_id_cancel.clone(), cx))),
                        )
                    }),
            )
            .when_some(run.error.clone(), |d, err| {
                d.child(div().p_3().rounded_md().bg(theme.critical().opacity(0.1)).text_sm().text_color(theme.critical()).child(err))
            })
            .when_some(run.pending_gate.clone(), |d, gate| {
                d.child(
                    div()
                        .p_3p5()
                        .rounded_lg()
                        .bg(theme.orange().opacity(0.1))
                        .border_1()
                        .border_color(theme.orange().opacity(0.4))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.orange()).child(format!("Human gate · {}", gate.title)))
                        .when(!gate.prompt.is_empty(), |d| d.child(div().text_sm().child(gate.prompt)))
                        .child(div().px_2().py_1().rounded_md().bg(theme.bg).border_1().border_color(theme.border).child(self.gate_note.clone()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    Self::button("gate-approve", "Approve & Continue", true, theme)
                                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.decide_gate(run_id_approve.clone(), true, window, cx))),
                                )
                                .child(
                                    Self::button("gate-reject", "Request Changes", false, theme)
                                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.decide_gate(run_id_reject.clone(), false, window, cx))),
                                ),
                        ),
                )
            })
            .when(run.status == RunStatus::WaitingOnSession, |d| {
                let stage_prompt = run.blueprint.stage(&run.current_stage).map(|s| s.prompt.clone()).unwrap_or_default();
                d.child(
                    div()
                        .p_3p5()
                        .rounded_lg()
                        .bg(theme.blue().opacity(0.08))
                        .border_1()
                        .border_color(theme.blue().opacity(0.35))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.blue()).child(format!("Interactive stage · {}", run.current_stage)))
                        .when(!stage_prompt.is_empty(), |d| d.child(div().text_xs().text_color(theme.secondary).child(stage_prompt)))
                        .child(div().px_2().py_1().rounded_md().bg(theme.bg).border_1().border_color(theme.border).child(self.gate_note.clone()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    Self::button(
                                        "interactive-session",
                                        if has_session { "Open Live Session" } else { "Start Coding Session" },
                                        true,
                                        theme,
                                    )
                                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.spawn_or_tell_session(&run_for_session, cx))),
                                )
                                .child(
                                    Self::button("interactive-complete", "Hand Back & Continue", false, theme)
                                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.complete_interactive(run_id_done.clone(), window, cx))),
                                ),
                        ),
                )
            })
            .when(run.status == RunStatus::WaitingOnPr, |d| {
                let urls = run.resolved_pr_urls();
                d.child(
                    div()
                        .p_3p5()
                        .rounded_lg()
                        .bg(theme.blue().opacity(0.08))
                        .border_1()
                        .border_color(theme.blue().opacity(0.35))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.blue()).child("PR & CI Gate · Waiting on GitHub"))
                        .child(div().text_xs().text_color(theme.secondary).child(if urls.is_empty() {
                            "Waiting for a pull request URL from the coding session. Checked automatically on every sync.".to_string()
                        } else {
                            format!("Watching: {}", urls.join(", "))
                        }))
                        .child(
                            Self::button("pr-check-now", "Check PR Status Now", true, theme)
                                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.poll_prs_async(cx))),
                        ),
                )
            })
            .when_some(
                if let RunSource::Plan { tasks, active_task, .. } = &run.source { Some((tasks.clone(), *active_task)) } else { None },
                |d, (tasks, active_task)| {
                    let run_id_base = run.id.clone();
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(format!("PLAN CHECKLIST ({}/{})", run.plan_progress().map(|p| p.0).unwrap_or(0), tasks.len())))
                            .child(
                                div()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(theme.border)
                                    .overflow_hidden()
                                    .children(tasks.into_iter().enumerate().map(|(i, task)| {
                                        let active = i == active_task && !run.status.is_terminal();
                                        let can_skip = matches!(task.status, TaskStatus::Pending | TaskStatus::Running | TaskStatus::WaitingAtGate);
                                        let rid = run_id_base.clone();
                                        let icon = match task.status {
                                            TaskStatus::Done => "☑",
                                            TaskStatus::Skipped => "−",
                                            TaskStatus::Failed => "✕",
                                            _ => "☐",
                                        };
                                        div()
                                            .px_3()
                                            .py_1p5()
                                            .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                                            .when(active, |d| d.bg(theme.row_selected))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(div().flex_none().text_xs().text_color(Self::task_color(task.status, theme)).child(icon))
                                            .child(div().flex_1().min_w_0().text_xs().truncate().child(task.text))
                                            .child(Self::pill(task.status.label(), Self::task_color(task.status, theme)))
                                            .when(can_skip, |d| {
                                                d.child(
                                                    Self::button(format!("skip-task-{i}"), "Skip", false, theme)
                                                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.skip_task(rid.clone(), i, cx))),
                                                )
                                            })
                                    })),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(format!("STAGE TIMELINE ({})", run.history.len())))
                    .when(run.history.is_empty(), |d| d.child(div().text_xs().text_color(theme.secondary).child("Starting first stage...")))
                    .children(run.history.iter().rev().enumerate().map(|(i, step)| {
                        let secs = step.duration_secs();
                        div()
                            .id(("hist-step", i))
                            .p_2p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.tile)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(step.stage_title.clone()))
                                    .child(Self::pill(step.mode.label(), Self::mode_color(step.mode, theme)))
                                    .child(Self::pill(step.status.clone(), if step.status == "failed" { theme.critical() } else { theme.good() }))
                                    .when(secs > 0, |d| d.child(div().text_xs().text_color(theme.tertiary).child(format!("{secs}s"))))
                                    .when_some(step.task_index, |d, idx| d.child(div().text_xs().text_color(theme.tertiary).child(format!("Task #{}", idx + 1)))),
                            )
                            .child(div().text_xs().text_color(theme.secondary).child(step.summary.clone()))
                            .when_some(step.transition_to.clone(), |d, next| {
                                let why = step.transition_reason.as_deref().unwrap_or("");
                                let is_loop = run.blueprint.is_loop_edge(&step.stage_id, &next);
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(if is_loop { theme.orange() } else { theme.blue() })
                                        .child(format!("{} {next}{}", if is_loop { "↺" } else { "→" }, if why.is_empty() { String::new() } else { format!(" · {why}") })),
                                )
                            })
                    })),
            )
            .when(!run.artifacts.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child("ARTIFACTS"))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_1p5()
                                .children(run.artifacts.keys().enumerate().map(|(i, key)| {
                                    let on = self.expanded_artifact.as_deref() == Some(key.as_str());
                                    let k = key.clone();
                                    Self::button(format!("art-{i}"), key.clone(), on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                        page.expanded_artifact = if page.expanded_artifact.as_deref() == Some(k.as_str()) { None } else { Some(k.clone()) };
                                        cx.notify();
                                    }))
                                })),
                        )
                        .when_some(
                            self.expanded_artifact.as_deref().and_then(|k| run.artifacts.get(k)),
                            |d, content| {
                                d.child(div().p_3().rounded_md().bg(theme.tile).border_1().border_color(theme.border).text_xs().child(content.chars().take(4000).collect::<String>()))
                            },
                        ),
                )
            })
    }
}

impl Render for BlueprintsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let active_gates = self.runs.iter().filter(|r| r.status == RunStatus::WaitingAtGate).count();
        let tab_bar = div()
            .flex_none()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .children(Tab::ALL.into_iter().map(|tab| {
                let on = self.tab == tab;
                let label = match tab {
                    Tab::Runs if active_gates > 0 => format!("Runs ({active_gates} gate{})", if active_gates == 1 { "" } else { "s" }),
                    Tab::Runs if !self.runs.is_empty() => format!("Runs ({})", self.runs.len()),
                    Tab::Plans if !self.plans.is_empty() => format!("From Plan ({})", self.plans.len()),
                    _ => tab.title().into(),
                };
                Self::button(format!("bp-tab-{}", tab.title()), label, on, &theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.tab = tab;
                    if tab == Tab::Runs {
                        page.runs = blueprint_run::list_runs();
                    }
                    cx.notify();
                }))
            }))
            .child(div().flex_1())
            .when(self.running_step, |d| d.child(Self::pill("Running stage...", theme.blue())))
            .child(
                Self::button("bp-reload", "Refresh", false, &theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.reload(cx))),
            );

        let content = match self.tab {
            Tab::Blueprint => self.blueprint_tab(&theme, cx).into_any_element(),
            Tab::Plans => self.plans_tab(&theme, cx).into_any_element(),
            Tab::Runs => self.runs_tab(&theme, cx).into_any_element(),
        };

        div()
            .id("blueprints-page")
            .size_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .bg(theme.bg)
            .text_color(theme.fg)
            .child(self.sidebar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(tab_bar)
                    .child(
                        div()
                            .id("blueprints-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when(self.loading && self.offered.is_empty(), |d| d.child(div().text_sm().text_color(theme.secondary).child("Loading blueprints...")))
                            .when_some(self.note.clone(), |d, (msg, err)| {
                                d.child(div().text_sm().text_color(if err { theme.critical() } else { theme.good() }).child(msg))
                            })
                            .child(content),
                    ),
            )
    }
}
