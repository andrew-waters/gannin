//! Settings, after Gannin's: for now only Projects, as Settings › Projects
//! has it, cut down to what a project is: the org's projects (each a
//! harness), which is home, and each one's name and repos.
//!
//! - Which harnesses are projects, and which is home, is this Mac's own
//!   (the org's settings in `~/.gannin/orgs/`). Making one home copies
//!   nothing: the org-wide files are read from its harness from then on.
//! - A project's name and repos are `.gannin/project.json` in its harness,
//!   so everyone who has it as a project gets the same. Edits stay here
//!   until Save to Harness, which asks first, then commits the file to the
//!   harness's default branch (or a pull request where it needs one),
//!   keeping the file's other keys.
//!
//! Boards and the harness's branch aren't here yet.

use crate::charts::Theme;
use crate::harness::Doc;
use crate::issues::Tooltip;
use crate::projects::{Project, WorkPrompt};
use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString, Subscription, Window};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;

/// The org's projects changed: the workspace reads them again.
pub struct ProjectsChanged;

impl EventEmitter<ProjectsChanged> for SettingsPage {}

#[derive(Clone, Copy, PartialEq)]
enum Picking {
    /// A repo to make a project's harness.
    Project,
    /// A repo to add to the selected project.
    Repo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordingTarget {
    Session,
    CommandBar,
}

pub struct SettingsPage {
    org: Option<String>,
    /// Home first.
    projects: Vec<Project>,
    loading: bool,
    /// The project being edited, by its harness's repo.
    selected: Option<String>,
    name: Entity<editor::Editor>,
    /// The selected project's repos as edited here.
    repos: Vec<String>,
    picking: Option<Picking>,
    search: Entity<editor::Editor>,
    /// Every repo the account owns, once fetched.
    account_repos: Option<Vec<String>>,
    saving: bool,
    checking: bool,
    /// What happened last, and whether it went wrong.
    note: Option<(String, bool)>,
    /// Selected harness prompt for picking up a ticket (Work on This).
    work_prompt: Option<WorkPrompt>,
    /// Prompt options loaded from the org's harnesses' `prompts/` directories.
    harness_prompts: Vec<Doc>,
    prompts_loading: bool,
    picking_prompt: bool,
    generation: u64,
    sounds: crate::sounds::SoundPrefs,
    available_sounds: Vec<crate::sounds::NativeSound>,
    picking_sound: Option<crate::sounds::SoundEvent>,
    auto_approve_max_risk: Option<String>,
    dictate: crate::dictate::DictatePrefs,
    available_voices: Vec<crate::dictate::TtsVoice>,
    api_key_input: Entity<editor::Editor>,
    api_key_note: Option<String>,
    tts_key_input: Entity<editor::Editor>,
    tts_key_note: Option<String>,
    kokoro_installing: bool,
    kokoro_note: Option<String>,
    local_endpoint_input: Entity<editor::Editor>,
    local_model_input: Entity<editor::Editor>,
    local_models: Vec<String>,
    local_models_loading: bool,
    local_models_note: Option<String>,
    recording_shortcut: Option<RecordingTarget>,
    shortcut_note: Option<String>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Drop for SettingsPage {
    fn drop(&mut self) {
        if self.recording_shortcut.is_some() {
            crate::dictate::set_recording_shortcut(false);
        }
    }
}

/// The account's repos, by org, fetched once a run.
static REPOS: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Every non-archived repo the account owns, by name. Off the main thread.
fn account_repos(org: &str) -> Result<Vec<String>, String> {
    if let Some(held) = REPOS.lock().ok().and_then(|r| r.as_ref().and_then(|m| m.get(org).cloned())) {
        return Ok(held);
    }
    let token = crate::auth::token().ok_or("Sign in to list the repositories.")?;
    let query = "query($login: String!, $cursor: String) { repositoryOwner(login: $login) { repositories(first: 100, after: $cursor, isArchived: false, ownerAffiliations: [OWNER], orderBy: { field: NAME, direction: ASC }) { pageInfo { hasNextPage endCursor } nodes { nameWithOwner } } } }";
    let mut repos = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let data = crate::github::graphql(&token, query, json!({ "login": org, "cursor": cursor })).map_err(|e| e.to_string())?;
        let connection = &data["repositoryOwner"]["repositories"];
        repos.extend(connection["nodes"].as_array().into_iter().flatten().filter_map(|n| n["nameWithOwner"].as_str().map(str::to_string)));
        match (connection["pageInfo"]["hasNextPage"].as_bool(), connection["pageInfo"]["endCursor"].as_str()) {
            (Some(true), Some(next)) if repos.len() < 5000 => cursor = Some(next.to_string()),
            _ => break,
        }
    }
    if let Ok(mut held) = REPOS.lock() {
        held.get_or_insert_with(HashMap::new).insert(org.to_string(), repos.clone());
    }
    Ok(repos)
}

/// `owner/name` typed in the picker, when it reads as one.
fn typed_repo(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches("https://github.com/").trim_end_matches('/').trim_end_matches(".git");
    let (owner, name) = text.split_once('/')?;
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

fn short(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

impl SettingsPage {
    pub fn new(org: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Name", window, cx);
            editor
        });
        let search = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Search repositories, or type owner/name", window, cx);
            editor
        });
        let api_key_input = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Paste Gemini (AIza…) or Anthropic (sk-ant-…) API key", window, cx);
            editor
        });
        let tts_key_input = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Paste OpenAI (sk-…) or ElevenLabs API key", window, cx);
            editor
        });
        let dictate_prefs = crate::dictate::prefs();
        let local_endpoint_input = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("http://localhost:11434", window, cx);
            editor.set_text(dictate_prefs.local_endpoint.clone(), window, cx);
            editor
        });
        let local_model_input = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("llama3.2, qwen2.5:7b, gemma3:4b…", window, cx);
            editor.set_text(dictate_prefs.local_model.clone(), window, cx);
            editor
        });
        let notify = |_: &mut Self, _: Entity<editor::Editor>, event: &editor::EditorEvent, cx: &mut Context<Self>| {
            if matches!(event, editor::EditorEvent::BufferEdited) {
                cx.notify();
            }
        };
        let subscriptions = vec![cx.subscribe(&name, notify), cx.subscribe(&search, notify), cx.observe_window_appearance(window, |_, _, cx| cx.notify())];
        let mut page = Self {
            org,
            projects: Vec::new(),
            loading: true,
            selected: None,
            name,
            repos: Vec::new(),
            picking: None,
            search,
            account_repos: None,
            saving: false,
            checking: false,
            note: None,
            work_prompt: None,
            harness_prompts: Vec::new(),
            prompts_loading: false,
            picking_prompt: false,
            generation: 0,
            sounds: crate::sounds::prefs(),
            available_sounds: crate::sounds::available(),
            picking_sound: None,
            auto_approve_max_risk: crate::schedule::Schedule::load().settings.auto_approve_max_risk,
            dictate: dictate_prefs,
            available_voices: crate::dictate::available_voices(),
            api_key_input,
            api_key_note: None,
            tts_key_input,
            tts_key_note: None,
            kokoro_installing: false,
            kokoro_note: None,
            local_endpoint_input,
            local_model_input,
            local_models: Vec::new(),
            local_models_loading: false,
            local_models_note: None,
            recording_shortcut: None,
            shortcut_note: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        page.load(window, cx);
        page
    }

    pub fn set_org(&mut self, org: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if org != self.org {
            self.org = org;
            self.selected = None;
            self.account_repos = None;
            self.picking = None;
            self.picking_prompt = false;
            self.work_prompt = None;
            self.harness_prompts.clear();
            self.note = None;
            self.load(window, cx);
        }
    }

    /// Reads the org's projects and harness prompts off the main thread (it runs git).
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else {
            self.loading = false;
            self.prompts_loading = false;
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        self.loading = true;
        self.prompts_loading = true;
        self.work_prompt = crate::projects::work_prompt(&org);
        cx.notify();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let (projects, prompts) = cx
                .background_executor()
                .spawn(async move { (crate::projects::load(&org).projects, crate::harness::load_prompts(&org)) })
                .await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |page, cx| {
                    if page.generation != generation {
                        return;
                    }
                    page.loading = false;
                    page.prompts_loading = false;
                    page.projects = projects;
                    page.harness_prompts = prompts;
                    let keep = page.selected.clone().filter(|id| page.projects.iter().any(|p| &p.id == id));
                    // An edit under way survives a reload of the same project.
                    if keep.is_none() || !page.changed(cx) {
                        let id = keep.or_else(|| page.projects.first().map(|p| p.id.clone()));
                        page.select(id, window, cx);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn set_work_prompt(&mut self, choice: Option<WorkPrompt>, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        self.picking_prompt = false;
        self.work_prompt = choice.clone();
        crate::projects::set_work_prompt(&org, choice.as_ref());
        cx.notify();
    }

    fn reload_prompts(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        if self.prompts_loading {
            return;
        }
        let generation = self.generation;
        self.prompts_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let prompts = cx.background_executor().spawn(async move { crate::harness::load_prompts(&org) }).await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.prompts_loading = false;
                page.harness_prompts = prompts;
                cx.notify();
            });
        })
        .detach();
    }

    fn project(&self) -> Option<&Project> {
        self.projects.iter().find(|p| Some(&p.id) == self.selected.as_ref())
    }

    fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = id;
        self.picking = None;
        let (name, repos) = self.project().map(|p| (p.name.clone(), p.repos.clone())).unwrap_or_default();
        self.repos = repos;
        self.name.update(cx, |editor, cx| editor.set_text(name, window, cx));
        cx.notify();
    }

    fn typed_name(&self, cx: &Context<Self>) -> String {
        self.name.read(cx).text(cx).trim().to_string()
    }

    /// Whether the name or repos differ from the harness's file.
    fn changed(&self, cx: &Context<Self>) -> bool {
        self.project().is_some_and(|p| p.name != self.typed_name(cx) || p.repos != self.repos)
    }

    /// Opens Add Project's picker, from the project switcher.
    pub fn start_adding_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking != Some(Picking::Project) {
            self.open_picker(Picking::Project, window, cx);
        }
    }

    fn open_picker(&mut self, picking: Picking, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = if self.picking == Some(picking) { None } else { Some(picking) };
        self.search.update(cx, |editor, cx| editor.set_text("", window, cx));
        if self.picking.is_some() {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        if self.account_repos.is_none() {
            if let Some(org) = self.org.clone() {
                cx.spawn(async move |this, cx| {
                    let listed = cx.background_executor().spawn(async move { account_repos(&org) }).await;
                    let _ = this.update(cx, |page, cx| {
                        match listed {
                            Ok(repos) => page.account_repos = Some(repos),
                            Err(error) => page.note = Some((error, true)),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// A repo picked: added at once when the account lists it; one typed
    /// is checked with GitHub first, so only one that exists and this token
    /// can read is added.
    fn pick(&mut self, repo: String, listed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picking) = self.picking else { return };
        if listed {
            self.add(picking, repo, window, cx);
            return;
        }
        self.checking = true;
        self.note = None;
        cx.notify();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let token = crate::auth::token().ok_or("Sign in to GitHub first.".to_string())?;
                    match crate::github::rest_get(&token, &format!("repos/{repo}")) {
                        Ok(value) => value["full_name"].as_str().map(str::to_string).ok_or(format!("GitHub couldn't find {repo}.")),
                        Err((404, _)) => Err(format!("GitHub couldn't find {repo}, or this token can't read it.")),
                        Err((_, message)) => Err(message),
                    }
                })
                .await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |page, cx| {
                    page.checking = false;
                    match found {
                        Ok(repo) => page.add(picking, repo, window, cx),
                        Err(error) => page.note = Some((error, true)),
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn add(&mut self, picking: Picking, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        self.picking = None;
        match picking {
            Picking::Repo => {
                if !self.repos.iter().any(|r| r.eq_ignore_ascii_case(&repo)) {
                    self.repos.push(repo);
                }
            }
            Picking::Project => {
                let Some(org) = self.org.clone() else { return };
                crate::projects::add_harness(&org, &repo);
                self.selected = Some(repo.clone());
                self.note = Some((format!("Added {repo} as a project."), false));
                self.changed_projects(window, cx);
            }
        }
        cx.notify();
    }

    /// Settings on this Mac changed: read the projects again, here and in
    /// the workspace.
    fn changed_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ProjectsChanged);
        self.load(window, cx);
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        let is_home = self.projects.first().is_some_and(|p| p.id == id);
        let next = self.projects.get(1).map(|p| p.name.clone());
        let detail = match (is_home, next) {
            (true, Some(next)) => format!("{id} and everything in it are untouched. It's home, so {next} becomes home, and the org's data is read from its harness from then on."),
            _ => format!("{id} and everything in it are untouched; the pilot stops reading it."),
        };
        let name = self.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_else(|| id.clone());
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Remove {name}?"), Some(&detail), &["Remove Project", "Cancel"], cx);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            crate::projects::remove_harness(&org, &id);
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |page, cx| {
                    if page.selected.as_deref() == Some(id.as_str()) {
                        page.selected = None;
                    }
                    page.note = Some((format!("Removed {name}."), false));
                    page.changed_projects(window, cx);
                });
            });
        })
        .detach();
    }

    fn make_home(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        let home = self.projects.first().map(|p| p.id.clone()).unwrap_or_default();
        let detail = format!("People's dates, leave, the working week, exclusions and views are read from home's harness. Nothing is copied: what {home} keeps stays there, and {id}'s own copy, if it has one, is read instead.");
        let answer = window.prompt(gpui::PromptLevel::Info, "Make it home?", Some(&detail), &["Make Home", "Cancel"], cx);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            crate::projects::make_home(&org, &id);
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |page, cx| page.changed_projects(window, cx));
            });
        })
        .detach();
    }

    /// Commits the project's name and repos to its harness, asked first.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(project)) = (self.org.clone(), self.project().cloned()) else { return };
        let name = self.typed_name(cx);
        if name.is_empty() {
            self.note = Some(("A project needs a name.".into(), true));
            cx.notify();
            return;
        }
        let repos = self.repos.clone();
        let harness = project.id.clone();
        let listed = if repos.is_empty() { "every repo".to_string() } else { repos.iter().map(|r| short(r)).collect::<Vec<_>>().join(", ") };
        let detail = format!("Commits .gannin/project.json to {harness}: {name}, {listed}. Everyone who has {harness} as a project gets the same, and git keeps the history.");
        let answer = window.prompt(gpui::PromptLevel::Info, "Save to the harness?", Some(&detail), &["Commit", "Cancel"], cx);
        let headline = format!("Update project {name}");
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.saving = true;
                page.note = None;
                cx.notify();
            });
            let committed = cx
                .background_executor()
                .spawn({
                    let (harness, name, repos) = (harness.clone(), name.clone(), repos.clone());
                    async move {
                        let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
                        let result = crate::review_record::commit_file(&token, &harness, ".gannin/project.json", &headline, &|existing| Some(crate::projects::project_file(existing, &name, &repos)));
                        crate::harness_git::refetch(&org, &harness);
                        result
                    }
                })
                .await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |page, cx| {
                    page.saving = false;
                    match committed {
                        Ok(Some(pull)) => page.note = Some((format!("{harness} needs changes reviewed, so it's in a pull request: {pull}"), false)),
                        Ok(None) => page.note = Some((format!("Saved to {harness}."), false)),
                        Err(error) => page.note = Some((format!("Couldn't save: {error}"), true)),
                    }
                    // Taken as saved, so a reload before the harness is read again keeps it.
                    if let Some(p) = page.projects.iter_mut().find(|p| p.id == harness) {
                        p.name = name.clone();
                        p.repos = repos.clone();
                    }
                    page.changed_projects(window, cx);
                });
            });
        })
        .detach();
    }

    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.selected.clone();
        self.select(id, window, cx);
    }

    // MARK: Pieces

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
            .map(|d| if primary { d.bg(theme.selected).border_color(theme.selected).text_color(theme.on_selected) } else { d.border_color(theme.border).hover(|s| s.bg(theme.row_selected)) })
            .child(label.into())
    }

    fn badge(label: &'static str, color: gpui::Hsla) -> impl IntoElement {
        div().flex_none().px_1p5().rounded_full().text_xs().bg(color.opacity(0.15)).text_color(color).child(label)
    }

    fn field(editor: &Entity<editor::Editor>, width: f32, theme: &Theme) -> impl IntoElement {
        div().w(px(width)).px_2().py_1().rounded_md().bg(theme.tile).border_1().border_color(theme.border).child(editor.clone())
    }

    fn outside(&self, repo: &str) -> bool {
        self.org.as_deref().is_some_and(|org| !repo.split('/').next().unwrap_or("").eq_ignore_ascii_case(org))
    }

    /// The repo picker: the account's repos not taken, filtered by what's
    /// typed, and the typed `owner/name` when it isn't listed.
    fn picker(&self, picking: Picking, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text(cx).trim().to_lowercase();
        let taken: Vec<String> = match picking {
            Picking::Project => self.projects.iter().map(|p| p.id.to_lowercase()).collect(),
            Picking::Repo => self.repos.iter().map(|r| r.to_lowercase()).collect(),
        };
        let all = self.account_repos.clone();
        let matches: Vec<String> = all.iter().flatten().filter(|r| !taken.contains(&r.to_lowercase()) && (query.is_empty() || r.to_lowercase().contains(&query))).take(60).cloned().collect();
        let typed = typed_repo(&query).filter(|t| !taken.contains(t) && !all.iter().flatten().any(|r| r.eq_ignore_ascii_case(t)));
        let row = |id: String, label: String, detail: Option<&'static str>, repo: String, listed: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.pick(repo.clone(), listed, window, cx)))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when_some(detail, |d, detail| d.child(div().flex_none().text_xs().text_color(theme.secondary).child(detail)))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .w(px(420.))
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(Self::field(&self.search, 402., theme))
            .child(
                div()
                    .id("picker-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when_some(typed, |d, typed| {
                        let detail = if picking == Picking::Repo && self.outside(&typed) { Some("Outside, checked with GitHub") } else { Some("Checked with GitHub") };
                        d.child(row(format!("typed-{typed}"), format!("Add {typed}"), detail, typed.clone(), false, cx))
                    })
                    .children(matches.into_iter().map(|repo| row(format!("pick-{repo}"), repo.clone(), None, repo, true, cx)))
                    .when(all.is_none(), |d| d.child(div().px_2().py_1().text_sm().text_color(theme.secondary).child("Listing the repositories")))
                    .when(self.checking, |d| d.child(div().px_2().py_1().text_sm().text_color(theme.secondary).child("Checking with GitHub"))),
            )
    }

    fn projects_list(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let home = self.projects.first().map(|p| p.id.clone());
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .children(self.projects.iter().enumerate().map(|(i, project)| {
                let selected = self.selected.as_deref() == Some(project.id.as_str());
                let is_home = home.as_deref() == Some(project.id.as_str());
                let repos = if project.repos.is_empty() { "every repo".to_string() } else if project.repos.len() == 1 { "1 repo".into() } else { format!("{} repos", project.repos.len()) };
                let (select, home_id, remove) = (project.id.clone(), project.id.clone(), project.id.clone());
                div()
                    .id(("project", i))
                    .group(SharedString::from(format!("project-{i}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.select(Some(select.clone()), window, cx)))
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
                                    .child(div().text_sm().font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(project.name.clone()))
                                    .when(is_home, |d| d.child(Self::badge("Home", theme.selected))),
                            )
                            .child(div().text_xs().text_color(theme.secondary).truncate().child(format!("{}, {repos}", project.id))),
                    )
                    .when(!is_home, |d| {
                        d.child(
                            div()
                                .id(("make-home", i))
                                .invisible()
                                .group_hover(SharedString::from(format!("project-{i}")), |s| s.visible())
                                .text_xs()
                                .text_color(theme.blue())
                                .cursor_pointer()
                                .tooltip(|_, cx| cx.new(|_| Tooltip("Read the org's data from this project's harness".into())).into())
                                .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    page.make_home(home_id.clone(), window, cx);
                                }))
                                .child("Make Home"),
                        )
                    })
                    .child(
                        div()
                            .id(("remove-project", i))
                            .px_1()
                            .rounded_sm()
                            .text_color(theme.tertiary)
                            .hover(|s| s.bg(theme.border))
                            .tooltip(|_, cx| cx.new(|_| Tooltip("Remove this project; its harness is untouched".into())).into())
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                page.remove(remove.clone(), window, cx);
                            }))
                            .child("×"),
                    )
            }))
    }

    fn details(&self, project: &Project, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.changed(cx);
        let label = |text: &str| div().w(px(110.)).flex_none().pt_1().text_sm().text_color(theme.secondary).child(text.to_string());
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(project.name.clone()))
            .child(div().flex().flex_row().child(label("Name")).child(Self::field(&self.name, 280., theme)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .child(label("Repositories"))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .when(self.repos.is_empty(), |d| d.child(div().text_sm().text_color(theme.orange()).child("None yet: every repo")))
                                    .children(self.repos.iter().enumerate().map(|(i, repo)| {
                                        let outside = self.outside(repo);
                                        let gone = repo.clone();
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_1()
                                            .pl_2()
                                            .pr_1()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(theme.tile)
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_sm()
                                            .child(if outside { repo.clone() } else { short(repo).to_string() })
                                            .when(outside, |d| d.child(Self::badge("Outside", theme.orange())))
                                            .child(
                                                div()
                                                    .id(("remove-repo", i))
                                                    .px_1()
                                                    .rounded_full()
                                                    .text_color(theme.tertiary)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(theme.row_selected))
                                                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                                        page.repos.retain(|r| r != &gone);
                                                        cx.notify();
                                                    }))
                                                    .child("×"),
                                            )
                                    }))
                                    .child(Self::button("add-repo", "Add Repository", false, theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.open_picker(Picking::Repo, window, cx)))),
                            )
                            .when(self.picking == Some(Picking::Repo), |d| d.child(self.picker(Picking::Repo, theme, cx)))
                            .child(div().text_xs().text_color(theme.secondary).child("Every other repo is left out of this project's pages. With none, it covers every repo the account owns.")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(div().flex_1().text_xs().text_color(theme.secondary).child(format!("Saved in {} as .gannin/project.json, so anyone who adds it as a project gets the same.", project.id)))
                    .when(changed, |d| d.child(Self::button("revert", "Revert", false, theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.revert(window, cx)))))
                    .child(
                        Self::button("save", if self.saving { "Saving" } else { "Save to Harness" }, changed, theme)
                            .when(!changed || self.saving, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                if changed && !page.saving {
                                    page.save(window, cx);
                                }
                            })),
                    ),
            )
    }
    fn sounds_section(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::sounds::{SoundEvent, SoundPrefs, VOLUME_STEPS};
        let enabled = self.sounds.enabled;
        let volume = self.sounds.volume;
        let changed_from_defaults = self.sounds != SoundPrefs::default();
        let source_hint = if cfg!(target_os = "macos") {
            "Uses macOS system sounds in /System/Library/Sounds and custom files in ~/Library/Sounds."
        } else {
            "Uses system sounds in /usr/share/sounds/freedesktop/stereo and custom files in ~/.local/share/sounds."
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .max_w(px(760.))
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_lg().font_weight(FontWeight::SEMIBOLD).child("Sounds"))
                    .when(changed_from_defaults, |d| {
                        d.child(
                            Self::button("sounds-reset", "Reset Defaults", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                page.sounds = SoundPrefs::default();
                                page.picking_sound = None;
                                crate::sounds::save(&page.sounds);
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        Self::button("sounds-toggle", if enabled { "On" } else { "Muted" }, enabled, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            page.sounds.enabled = !page.sounds.enabled;
                            crate::sounds::save(&page.sounds);
                            cx.notify();
                        })),
                    ),
            )
            .child(div().text_sm().text_color(theme.secondary).child(
                "Play native sounds on this machine when PRs, reviews, or agents need you — including for sessions running on remote servers. Held during Focus mode and quiet hours (22:00–07:00).",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .when(!enabled, |d| d.opacity(0.55))
                    .child(div().text_sm().text_color(theme.secondary).child("Volume"))
                    .children(VOLUME_STEPS.into_iter().map(|(pct, label)| {
                        Self::button(format!("sound-vol-{pct}"), label, volume == pct, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.sounds.volume = pct;
                            crate::sounds::save(&page.sounds);
                            if let Some(sample) = SoundEvent::ALL.into_iter().find_map(|e| page.sounds.sound_for(e)) {
                                crate::sounds::preview(&sample, pct);
                            }
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .when(!enabled, |d| d.opacity(0.55))
                    .children(SoundEvent::ALL.into_iter().enumerate().map(|(i, event)| {
                        let chosen = self.sounds.sound_for(event);
                        let open = self.picking_sound == Some(event);
                        let chosen_label = chosen.as_deref().unwrap_or("Off");
                        let test_sound = chosen.clone();
                        div()
                            .flex()
                            .flex_col()
                            .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_3()
                                    .px_3()
                                    .py_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(event.label()))
                                            .child(div().text_xs().text_color(theme.secondary).child(event.description())),
                                    )
                                    .when_some(test_sound, |d, name| {
                                        d.child(
                                            Self::button(format!("sound-test-{}", event.key()), "Test", false, theme)
                                                .tooltip(|_, cx| cx.new(|_| Tooltip("Preview this sound".into())).into())
                                                .on_click(cx.listener(move |page, _: &ClickEvent, _, _| {
                                                    crate::sounds::preview(&name, page.sounds.volume);
                                                })),
                                        )
                                    })
                                    .child(
                                        Self::button(format!("sound-pick-{}", event.key()), format!("{chosen_label} ▾"), open, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                            if page.picking_sound == Some(event) {
                                                page.picking_sound = None;
                                            } else {
                                                page.available_sounds = crate::sounds::available();
                                                page.picking_sound = Some(event);
                                            }
                                            cx.notify();
                                        })),
                                    ),
                            )
                            .when(open, |d| {
                                let is_off = chosen.is_none();
                                d.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .px_3()
                                        .py_2()
                                        .bg(theme.tile)
                                        .border_t_1()
                                        .border_color(theme.border)
                                        .child(
                                            Self::button(format!("sound-opt-{}-off", event.key()), "Off", is_off, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                                page.sounds.set_sound(event, None);
                                                crate::sounds::save(&page.sounds);
                                                cx.notify();
                                            })),
                                        )
                                        .children(self.available_sounds.iter().enumerate().map(|(j, native)| {
                                            let selected = chosen.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&native.name));
                                            let name = native.name.clone();
                                            let label = if native.custom { format!("{} · custom", native.name) } else { native.name.clone() };
                                            Self::button(format!("sound-opt-{}-{j}", event.key()), label, selected, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                                page.sounds.set_sound(event, Some(name.clone()));
                                                crate::sounds::save(&page.sounds);
                                                crate::sounds::preview(&name, page.sounds.volume);
                                                cx.notify();
                                            }))
                                        }))
                                        .when(self.available_sounds.is_empty(), |d| {
                                            d.child(div().text_xs().text_color(theme.secondary).child("No native sound files found on this machine."))
                                        }),
                                )
                            })
                    })),
            )
            .child(div().text_xs().text_color(theme.tertiary).child(source_hint))
    }

    fn work_prompt_section(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let matched = self.work_prompt.as_ref().and_then(|sel| {
            self.harness_prompts
                .iter()
                .find(|d| d.path == sel.path && sel.harness.as_deref().is_none_or(|h| h.eq_ignore_ascii_case(&d.harness)))
        });
        let multi_harness = {
            let mut harnesses: Vec<String> = self.harness_prompts.iter().map(|d| d.harness.to_lowercase()).collect();
            harnesses.sort();
            harnesses.dedup();
            harnesses.len() > 1
        };
        let label = match (&self.work_prompt, matched) {
            (None, _) => "None (Gannin's default)".to_string(),
            (Some(_), Some(doc)) => doc.title.clone(),
            (Some(sel), None) => sel.path.rsplit('/').next().unwrap_or(&sel.path).to_string(),
        };
        let has_selection = self.work_prompt.is_some();
        let row = |id: String, title: String, subtitle: Option<String>, selected: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(theme.row_selected))
                .hover(|s| s.bg(theme.row_selected))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).truncate().child(title))
                        .when_some(subtitle, |d, sub| d.child(div().text_xs().text_color(theme.secondary).truncate().child(sub))),
                )
                .when(selected, |d| d.child(div().flex_none().text_xs().text_color(theme.selected).child("✓")))
        };

        let picker = self.picking_prompt.then(|| {
            let mut list = div()
                .id("work-prompt-picker-list")
                .max_h(px(280.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    row(
                        "work-prompt-none".into(),
                        "None (Gannin's default)".into(),
                        Some("Use only Gannin's built-in opening prompt".into()),
                        self.work_prompt.is_none(),
                    )
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.set_work_prompt(None, cx))),
                )
                .child(div().mx_2().my_1().h(px(1.)).bg(theme.border));

            if self.prompts_loading && self.harness_prompts.is_empty() {
                list = list.child(div().px_2p5().py_1p5().text_xs().text_color(theme.secondary).child("Reading harness prompts…"));
            } else if self.harness_prompts.is_empty() {
                list = list.child(div().px_2p5().py_1p5().text_xs().text_color(theme.secondary).child("No prompts found in the harness's prompts/ folder."));
            } else {
                for (i, doc) in self.harness_prompts.iter().enumerate() {
                    let is_selected = self.work_prompt.as_ref().is_some_and(|sel| {
                        sel.path == doc.path && sel.harness.as_deref().is_none_or(|h| h.eq_ignore_ascii_case(&doc.harness))
                    });
                    let sub = match (&doc.summary, multi_harness) {
                        (Some(sum), true) => Some(format!("{} · {sum}", doc.harness)),
                        (Some(sum), false) => Some(sum.clone()),
                        (None, true) => Some(format!("{} · {}", doc.harness, doc.path)),
                        (None, false) => Some(doc.path.clone()),
                    };
                    let choice = WorkPrompt { path: doc.path.clone(), harness: Some(doc.harness.clone()) };
                    list = list.child(
                        row(format!("work-prompt-opt-{i}"), doc.title.clone(), sub, is_selected)
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.set_work_prompt(Some(choice.clone()), cx))),
                    );
                }
            }

            div()
                .flex()
                .flex_col()
                .p_1p5()
                .w(px(460.))
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .child(list)
        });

        let caption = self.work_prompt.as_ref().map(|sel| {
            if let Some(doc) = matched {
                let path = if multi_harness { format!("{} · {}", doc.harness, doc.path) } else { doc.path.clone() };
                match &doc.summary {
                    Some(sum) => div().text_xs().text_color(theme.secondary).child(format!("{path} — {sum}")),
                    None => div().text_xs().text_color(theme.secondary).child(path),
                }
            } else if self.prompts_loading {
                div().text_xs().text_color(theme.secondary).child(sel.path.clone())
            } else {
                div()
                    .text_xs()
                    .text_color(theme.orange())
                    .child(format!("Not in the harness right now — will still try to read {} when starting a ticket.", sel.path))
            }
        });

        div()
            .flex()
            .flex_col()
            .gap_2()
            .max_w(px(760.))
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Ticket Pickup Prompt"))
            .child(div().text_sm().text_color(theme.secondary).child(
                "Prompt from the harness's prompts/ folder injected when you start working on a ticket (Work on This).",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("work-prompt-toggle")
                            .min_w(px(280.))
                            .max_w(px(460.))
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if self.picking_prompt || has_selection { theme.selected } else { theme.border })
                            .bg(theme.tile)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.row_selected))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                page.picking_prompt = !page.picking_prompt;
                                if page.picking_prompt {
                                    page.reload_prompts(cx);
                                }
                                cx.notify();
                            }))
                            .child(div().flex_1().min_w_0().text_sm().truncate().child(label))
                            .child(div().flex_none().text_xs().text_color(theme.secondary).child(if self.picking_prompt { "▴" } else { "▾" })),
                    )
                    .when(has_selection, |d| {
                        d.child(
                            Self::button("work-prompt-clear", "Clear", false, theme)
                                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.set_work_prompt(None, cx))),
                        )
                    }),
            )
            .when_some(picker, |d, p| d.child(p))
            .when_some(caption, |d, c| d.child(c))
    }

    fn install_kokoro(&mut self, cx: &mut Context<Self>) {
        if self.kokoro_installing {
            return;
        }
        self.kokoro_installing = true;
        self.kokoro_note = Some("Downloading Kokoro-82M (~88 MB) and setting up uv environment…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { crate::tts::install_kokoro() }).await;
            let _ = this.update(cx, |page, cx| {
                page.kokoro_installing = false;
                match res {
                    Ok(()) => {
                        page.kokoro_note = Some("Kokoro-82M installed and ready!".into());
                        crate::dictate::preview_voice(Some(&page.dictate.kokoro_voice), page.dictate.tts_rate);
                    }
                    Err(e) => {
                        page.kokoro_note = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_local_models(&mut self, cx: &mut Context<Self>) {
        let endpoint = self.local_endpoint_input.read(cx).text(cx).trim().to_string();
        let endpoint = if endpoint.is_empty() {
            self.dictate.local_endpoint.clone()
        } else {
            endpoint
        };
        self.local_models_loading = true;
        self.local_models_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { crate::voice_convo::discover_local_models(&endpoint) })
                .await;
            let _ = this.update(cx, |page, cx| {
                page.local_models_loading = false;
                match found {
                    Ok(models) => {
                        page.local_models_note = Some(format!("Found {} local model{}.", models.len(), if models.len() == 1 { "" } else { "s" }));
                        page.local_models = models;
                    }
                    Err(err) => {
                        page.local_models.clear();
                        page.local_models_note = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_dictate_shortcut(&mut self, target: RecordingTarget, canonical: String, cx: &mut Context<Self>) {
        self.recording_shortcut = None;
        crate::dictate::set_recording_shortcut(false);
        self.shortcut_note = None;
        match target {
            RecordingTarget::Session => self.dictate.shortcut = canonical,
            RecordingTarget::CommandBar => self.dictate.command_shortcut = canonical,
        }
        crate::dictate::save_prefs(&self.dictate);
        cx.notify();
    }

    fn dictation_section(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = crate::dictate::Shortcut::parse(&self.dictate.shortcut)
            .unwrap_or_else(crate::dictate::current_shortcut);
        let current_canonical = current.canonical();
        let current_display = current.display();
        let cmd_current = crate::dictate::Shortcut::parse(&self.dictate.command_shortcut)
            .unwrap_or_else(crate::dictate::current_command_shortcut);
        let cmd_canonical = cmd_current.canonical();
        let cmd_display = cmd_current.display();
        let hold = self.dictate.hold_to_talk;
        let auto_send = self.dictate.auto_send;
        let cmd_auto_run = self.dictate.command_auto_run;
        let rec_session = self.recording_shortcut == Some(RecordingTarget::Session);
        let rec_cmd = self.recording_shortcut == Some(RecordingTarget::CommandBar);
        let summary = match (hold, auto_send) {
            (true, true) => format!("In sessions: hold {current_display} to speak, release to auto-send. Anywhere: {cmd_display} opens the Voice Command Bar."),
            (true, false) => format!("In sessions: hold {current_display} to speak, release to review. Anywhere: {cmd_display} opens the Voice Command Bar."),
            (false, true) => format!("In sessions: press {current_display} to start/stop and auto-send. Anywhere: {cmd_display} opens the Voice Command Bar."),
            (false, false) => format!("In sessions: press {current_display} to start/stop and review. Anywhere: {cmd_display} opens the Voice Command Bar."),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .max_w(px(760.))
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Voice Dictation"))
            .child(div().text_sm().text_color(theme.secondary).child(
                "Dictate prompts locally on this Mac into local or SSH LLM sessions, or speak app commands to navigate, filter PRs/issues, and start sessions.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Mode"))
                    .child(Self::button("dictate-mode-toggle", "Toggle", !hold, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.hold_to_talk = false;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    })))
                    .child(Self::button("dictate-mode-hold", "Hold to talk", hold, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.hold_to_talk = true;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("On stop"))
                    .child(Self::button("dictate-send-review", "Review first", !auto_send, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.auto_send = false;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    })))
                    .child(Self::button("dictate-send-auto", "Auto-send", auto_send, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.auto_send = true;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Session key"))
                    .children(crate::dictate::preset_shortcuts().into_iter().enumerate().map(|(i, (spec, label))| {
                        let parsed = crate::dictate::Shortcut::parse(spec).map(|s| s.canonical()).unwrap_or_else(|| spec.to_string());
                        let on = !rec_session && parsed == current_canonical;
                        Self::button(format!("dictate-key-{i}"), label, on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.set_dictate_shortcut(RecordingTarget::Session, parsed.clone(), cx);
                        }))
                    }))
                    .child(
                        Self::button(
                            "dictate-key-record",
                            if rec_session { "Press shortcut… (Esc to cancel)".to_string() } else { format!("Record ({current_display})") },
                            rec_session,
                            theme,
                        )
                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                            let next = (!rec_session).then_some(RecordingTarget::Session);
                            page.recording_shortcut = next;
                            crate::dictate::set_recording_shortcut(next.is_some());
                            page.shortcut_note = None;
                            if next.is_some() {
                                window.focus(&page.focus, cx);
                            }
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Command bar"))
                    .children(crate::dictate::command_preset_shortcuts().into_iter().enumerate().map(|(i, (spec, label))| {
                        let parsed = crate::dictate::Shortcut::parse(spec).map(|s| s.canonical()).unwrap_or_else(|| spec.to_string());
                        let on = !rec_cmd && parsed == cmd_canonical;
                        Self::button(format!("dictate-cmd-key-{i}"), label, on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.set_dictate_shortcut(RecordingTarget::CommandBar, parsed.clone(), cx);
                        }))
                    }))
                    .child(
                        Self::button(
                            "dictate-cmd-key-record",
                            if rec_cmd { "Press shortcut… (Esc to cancel)".to_string() } else { format!("Record ({cmd_display})") },
                            rec_cmd,
                            theme,
                        )
                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                            let next = (!rec_cmd).then_some(RecordingTarget::CommandBar);
                            page.recording_shortcut = next;
                            crate::dictate::set_recording_shortcut(next.is_some());
                            page.shortcut_note = None;
                            if next.is_some() {
                                window.focus(&page.focus, cx);
                            }
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Session launches"))
                    .child(Self::button("dictate-cmd-confirm", "Confirm first", !cmd_auto_run, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.command_auto_run = false;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    })))
                    .child(Self::button("dictate-cmd-autorun", "Launch immediately", cmd_auto_run, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.command_auto_run = true;
                        crate::dictate::save_prefs(&page.dictate);
                        cx.notify();
                    }))),
            )
            .child(div().mt_1().h(px(1.)).bg(theme.border))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Voice Conversation (Talk to Gannin)"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Speed / engine"))
                    .children(crate::dictate::VoiceEngine::ALL.into_iter().enumerate().map(|(i, engine)| {
                        let on = self.dictate.voice_engine == engine;
                        Self::button(format!("voice-engine-{i}"), engine.label(), on, theme)
                            .tooltip(move |_, cx| cx.new(|_| Tooltip(engine.description().into())).into())
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.dictate.voice_engine = engine;
                                crate::dictate::save_prefs(&page.dictate);
                                if engine == crate::dictate::VoiceEngine::LocalModel && page.local_models.is_empty() {
                                    page.refresh_local_models(cx);
                                }
                                cx.notify();
                            }))
                    })),
            )
            .child(div().text_xs().text_color(theme.secondary).child(self.dictate.voice_engine.description()))
            .when(self.dictate.voice_engine == crate::dictate::VoiceEngine::LocalModel, |d| {
                let current_model = self.dictate.local_model.clone();
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_2p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.tile)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(72.)).flex_none().text_xs().text_color(theme.secondary).child("Endpoint"))
                                .child(div().flex_1().min_w_0().px_2().py_1().rounded_md().border_1().border_color(theme.border).bg(theme.bg).child(self.local_endpoint_input.clone()))
                                .child(Self::button("local-model-save", "Save", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    let ep = page.local_endpoint_input.read(cx).text(cx).trim().to_string();
                                    let model = page.local_model_input.read(cx).text(cx).trim().to_string();
                                    if !ep.is_empty() {
                                        page.dictate.local_endpoint = crate::voice_convo::normalize_local_base(&ep);
                                    }
                                    if !model.is_empty() {
                                        page.dictate.local_model = model;
                                    }
                                    crate::dictate::save_prefs(&page.dictate);
                                    page.local_models_note = Some(format!("Saved: {} @ {}", page.dictate.local_model, page.dictate.local_endpoint));
                                    cx.notify();
                                })))
                                .child(
                                    Self::button(
                                        "local-model-refresh",
                                        if self.local_models_loading { "Checking…" } else { "Detect" },
                                        false,
                                        theme,
                                    )
                                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.refresh_local_models(cx))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(72.)).flex_none().text_xs().text_color(theme.secondary).child("Model"))
                                .child(div().flex_1().min_w_0().px_2().py_1().rounded_md().border_1().border_color(theme.border).bg(theme.bg).child(self.local_model_input.clone()))
                                .child(Self::button("local-ep-ollama", "Ollama :11434", false, theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                    page.dictate.local_endpoint = "http://localhost:11434".into();
                                    page.local_endpoint_input.update(cx, |e, cx| e.set_text("http://localhost:11434", window, cx));
                                    crate::dictate::save_prefs(&page.dictate);
                                    page.refresh_local_models(cx);
                                })))
                                .child(Self::button("local-ep-lmstudio", "LM Studio :1234", false, theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                    page.dictate.local_endpoint = "http://localhost:1234".into();
                                    page.local_endpoint_input.update(cx, |e, cx| e.set_text("http://localhost:1234", window, cx));
                                    crate::dictate::save_prefs(&page.dictate);
                                    page.refresh_local_models(cx);
                                }))),
                        )
                        .when(!self.local_models.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(self.local_models.iter().take(12).enumerate().map(|(i, name)| {
                                        let on = current_model.eq_ignore_ascii_case(name);
                                        let picked = name.clone();
                                        Self::button(format!("local-model-pick-{i}"), name.clone(), on, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                            page.dictate.local_model = picked.clone();
                                            page.local_model_input.update(cx, |e, cx| e.set_text(picked.clone(), window, cx));
                                            crate::dictate::save_prefs(&page.dictate);
                                            cx.notify();
                                        }))
                                    })),
                            )
                        })
                        .when_some(self.local_models_note.clone(), |d, n| d.child(div().text_xs().text_color(theme.secondary).child(n))),
                )
            })
            .when(self.dictate.voice_engine == crate::dictate::VoiceEngine::DirectApi, |d| {
                let status_text = match crate::voice_convo::active_direct_api() {
                    Some((prov, _, src)) => format!("Active: {prov} ({src})"),
                    None => "No key set yet — falls back to Fast CLI until a Gemini or Anthropic key is saved or exported.".into(),
                };
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .p_2p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.tile)
                        .child(div().text_xs().text_color(theme.secondary).child(status_text))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().px_2().py_1().rounded_md().border_1().border_color(theme.border).bg(theme.bg).child(self.api_key_input.clone()))
                                .child(Self::button("voice-api-save", "Save Key", false, theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                    let raw = page.api_key_input.read(cx).text(cx).trim().to_string();
                                    if raw.is_empty() {
                                        return;
                                    }
                                    let mut keys = crate::voice_convo::load_api_keys();
                                    if raw.starts_with("sk-ant-") {
                                        keys.anthropic_api_key = Some(raw);
                                        page.api_key_note = Some("Saved Anthropic API key to ~/.gannin/voice-api.json.".into());
                                    } else {
                                        keys.gemini_api_key = Some(raw);
                                        page.api_key_note = Some("Saved Gemini API key to ~/.gannin/voice-api.json.".into());
                                    }
                                    crate::voice_convo::save_api_keys(&keys);
                                    page.api_key_input.update(cx, |e, cx| e.set_text("", window, cx));
                                    cx.notify();
                                })))
                                .child(Self::button("voice-api-clear", "Clear", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    crate::voice_convo::save_api_keys(&crate::voice_convo::VoiceApiKeys::default());
                                    page.api_key_note = Some("Cleared saved API keys.".into());
                                    cx.notify();
                                }))),
                        )
                        .when_some(self.api_key_note.clone(), |d, n| d.child(div().text_xs().text_color(theme.selected).child(n))),
                )
            })
            .child(div().mt_1().h(px(1.)).bg(theme.border))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Voice Output (Spoken Replies)"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Voice engine"))
                    .children(crate::tts::TtsProvider::ALL.into_iter().enumerate().map(|(i, provider)| {
                        let on = self.dictate.tts_provider == provider;
                        Self::button(format!("tts-provider-{i}"), provider.label(), on, theme)
                            .tooltip(move |_, cx| cx.new(|_| Tooltip(provider.description().into())).into())
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.dictate.tts_provider = provider;
                                crate::dictate::save_prefs(&page.dictate);
                                cx.notify();
                            }))
                    })),
            )
            .child(div().text_xs().text_color(theme.secondary).child(self.dictate.tts_provider.description()))
            .when(self.dictate.tts_provider == crate::tts::TtsProvider::LocalKokoro, |d| {
                let ready = crate::tts::kokoro_installed();
                let status = if ready {
                    "Ready — local Kokoro-82M int8 model installed in ~/.gannin/kokoro (0 MB RAM when idle)."
                } else {
                    "Not installed yet — ~88 MB download + isolated Python 3.12 env via uv."
                };
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .p_2p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.tile)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().min_w_0().text_xs().text_color(theme.secondary).child(status))
                                .when(!ready, |row| {
                                    row.child(
                                        Self::button(
                                            "kokoro-install",
                                            if self.kokoro_installing { "Installing…" } else { "Install Kokoro" },
                                            false,
                                            theme,
                                        )
                                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.install_kokoro(cx))),
                                    )
                                }),
                        )
                        .when_some(self.kokoro_note.clone(), |box_d, n| box_d.child(div().text_xs().text_color(theme.selected).child(n))),
                )
            })
            .when(
                matches!(self.dictate.tts_provider, crate::tts::TtsProvider::OpenAi | crate::tts::TtsProvider::ElevenLabs),
                |d| {
                    let is_openai = self.dictate.tts_provider == crate::tts::TtsProvider::OpenAi;
                    let status_text = if is_openai {
                        match crate::voice_convo::active_openai_key() {
                            Some((_, src)) => format!("Active: OpenAI ({src})"),
                            None => "No OpenAI key set — falls back to macOS voice until OPENAI_API_KEY is exported or saved below.".into(),
                        }
                    } else {
                        match crate::voice_convo::active_elevenlabs_key() {
                            Some((_, src)) => format!("Active: ElevenLabs ({src})"),
                            None => "No ElevenLabs key set — falls back to macOS voice until ELEVENLABS_API_KEY is exported or saved below.".into(),
                        }
                    };
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .p_2p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.tile)
                            .child(div().text_xs().text_color(theme.secondary).child(status_text))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().px_2().py_1().rounded_md().border_1().border_color(theme.border).bg(theme.bg).child(self.tts_key_input.clone()))
                                    .child(Self::button("tts-api-save", "Save Key", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                        let raw = page.tts_key_input.read(cx).text(cx).trim().to_string();
                                        if raw.is_empty() {
                                            return;
                                        }
                                        let mut keys = crate::voice_convo::load_api_keys();
                                        if is_openai {
                                            keys.openai_api_key = Some(raw);
                                            page.tts_key_note = Some("Saved OpenAI TTS key to ~/.gannin/voice-api.json.".into());
                                        } else {
                                            keys.elevenlabs_api_key = Some(raw);
                                            page.tts_key_note = Some("Saved ElevenLabs API key to ~/.gannin/voice-api.json.".into());
                                        }
                                        crate::voice_convo::save_api_keys(&keys);
                                        page.tts_key_input.update(cx, |e, cx| e.set_text("", window, cx));
                                        cx.notify();
                                    })))
                                    .child(Self::button("tts-api-clear", "Clear", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                        let mut keys = crate::voice_convo::load_api_keys();
                                        if is_openai {
                                            keys.openai_api_key = None;
                                            page.tts_key_note = Some("Cleared saved OpenAI TTS key.".into());
                                        } else {
                                            keys.elevenlabs_api_key = None;
                                            page.tts_key_note = Some("Cleared saved ElevenLabs key.".into());
                                        }
                                        crate::voice_convo::save_api_keys(&keys);
                                        cx.notify();
                                    }))),
                            )
                            .when_some(self.tts_key_note.clone(), |box_d, n| box_d.child(div().text_xs().text_color(theme.selected).child(n))),
                    )
                },
            )
            .child(match self.dictate.tts_provider {
                crate::tts::TtsProvider::MacOs => div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Voice"))
                    .child(Self::button("tts-voice-default", "System", self.dictate.tts_voice.is_none(), theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.dictate.tts_voice = None;
                        crate::dictate::save_prefs(&page.dictate);
                        crate::dictate::preview_voice(None, page.dictate.tts_rate);
                        cx.notify();
                    })))
                    .children(self.available_voices.iter().take(8).enumerate().map(|(i, voice)| {
                        let selected = self.dictate.tts_voice.as_deref() == Some(voice.id.as_str());
                        let id = voice.id.clone();
                        let label = if voice.quality >= 2 { format!("{} ★", voice.name) } else { voice.name.clone() };
                        Self::button(format!("tts-voice-{i}"), label, selected, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.tts_voice = Some(id.clone());
                            crate::dictate::save_prefs(&page.dictate);
                            crate::dictate::preview_voice(Some(&id), page.dictate.tts_rate);
                            cx.notify();
                        }))
                    }))
                    .child(Self::button("tts-voice-test", "Test", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, _| {
                        crate::dictate::preview_voice(page.dictate.tts_voice.as_deref(), page.dictate.tts_rate);
                    }))),
                crate::tts::TtsProvider::LocalKokoro => div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Kokoro voice"))
                    .children(crate::tts::KOKORO_VOICES.iter().enumerate().map(|(i, (id, label))| {
                        let selected = self.dictate.kokoro_voice == *id;
                        let voice_id = (*id).to_string();
                        Self::button(format!("kokoro-voice-{i}"), *label, selected, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.kokoro_voice = voice_id.clone();
                            crate::dictate::save_prefs(&page.dictate);
                            crate::dictate::preview_voice(Some(&voice_id), page.dictate.tts_rate);
                            cx.notify();
                        }))
                    }))
                    .child(Self::button("tts-voice-test", "Test", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, _| {
                        crate::dictate::preview_voice(Some(&page.dictate.kokoro_voice), page.dictate.tts_rate);
                    }))),
                crate::tts::TtsProvider::OpenAi => div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("OpenAI voice"))
                    .children(crate::tts::OPENAI_VOICES.iter().enumerate().map(|(i, (id, label))| {
                        let selected = self.dictate.openai_voice == *id;
                        let voice_id = (*id).to_string();
                        Self::button(format!("openai-voice-{i}"), *label, selected, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.openai_voice = voice_id.clone();
                            crate::dictate::save_prefs(&page.dictate);
                            crate::dictate::preview_voice(Some(&voice_id), page.dictate.tts_rate);
                            cx.notify();
                        }))
                    }))
                    .child(Self::button("tts-voice-test", "Test", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, _| {
                        crate::dictate::preview_voice(Some(&page.dictate.openai_voice), page.dictate.tts_rate);
                    }))),
                crate::tts::TtsProvider::ElevenLabs => div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("ElevenLabs voice"))
                    .children(crate::tts::ELEVENLABS_VOICES.iter().enumerate().map(|(i, (id, label))| {
                        let selected = self.dictate.elevenlabs_voice == *id;
                        let voice_id = (*id).to_string();
                        Self::button(format!("elevenlabs-voice-{i}"), *label, selected, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.elevenlabs_voice = voice_id.clone();
                            crate::dictate::save_prefs(&page.dictate);
                            crate::dictate::preview_voice(Some(&voice_id), page.dictate.tts_rate);
                            cx.notify();
                        }))
                    }))
                    .child(Self::button("tts-voice-test", "Test", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, _| {
                        crate::dictate::preview_voice(Some(&page.dictate.elevenlabs_voice), page.dictate.tts_rate);
                    }))),
            })
            .when_some(crate::tts::last_error(), |d, err| {
                d.child(div().text_xs().text_color(theme.orange()).child(format!("Last TTS notice: {err}")))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Speech speed"))
                    .children([(1.0_f32, "Normal"), (1.12_f32, "Brisk"), (1.25_f32, "Fast")].into_iter().enumerate().map(|(i, (rate, label))| {
                        let on = (self.dictate.tts_rate - rate).abs() < 0.05;
                        Self::button(format!("tts-rate-{i}"), label, on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.tts_rate = rate;
                            crate::dictate::save_prefs(&page.dictate);
                            let preview_id = match page.dictate.tts_provider {
                                crate::tts::TtsProvider::MacOs => page.dictate.tts_voice.as_deref(),
                                crate::tts::TtsProvider::LocalKokoro => Some(page.dictate.kokoro_voice.as_str()),
                                crate::tts::TtsProvider::OpenAi => Some(page.dictate.openai_voice.as_str()),
                                crate::tts::TtsProvider::ElevenLabs => Some(page.dictate.elevenlabs_voice.as_str()),
                            };
                            crate::dictate::preview_voice(preview_id, rate);
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(120.)).flex_none().text_sm().text_color(theme.secondary).child("Turn pause"))
                    .children([(900_u64, "Short (0.9s)"), (1300_u64, "Normal (1.3s)"), (2000_u64, "Relaxed (2.0s)")].into_iter().enumerate().map(|(i, (ms, label))| {
                        let on = self.dictate.silence_ms == ms;
                        Self::button(format!("tts-silence-{i}"), label, on, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.dictate.silence_ms = ms;
                            crate::dictate::save_prefs(&page.dictate);
                            cx.notify();
                        }))
                    })),
            )
            .when_some(self.shortcut_note.clone(), |d, note| {
                d.child(div().text_xs().text_color(theme.orange()).child(note))
            })
            .child(div().text_xs().text_color(theme.secondary).child(summary))
    }

    fn auto_approve_section(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.auto_approve_max_risk.as_deref().unwrap_or("low");
        let desc = crate::approve::RISK_LEVELS
            .iter()
            .find(|(k, _, _)| *k == current)
            .map(|(_, _, d)| *d)
            .unwrap_or("Auto-approve low merge risk only");
        let sched = crate::schedule::Schedule::load();
        let overridden = sched.windows.iter().filter(|w| w.approve.enabled && w.approve.max_risk.is_some()).count();
        let active_windows = sched.windows.iter().filter(|w| w.approve.enabled).count();
        let window_note = if active_windows == 0 {
            "No scheduled review windows currently have auto-approve enabled (turn it on per window in Schedule).".to_string()
        } else if overridden == 0 {
            format!(
                "Applies to {} scheduled review window{} with auto-approve enabled.",
                active_windows,
                if active_windows == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "Applies to scheduled review windows without a per-window override ({} of {} currently override risk in Schedule).",
                overridden, active_windows
            )
        };
        let trigger = sched.settings.re_review_trigger;
        let settle = sched.settings.re_review_settle_seconds;
        let finish_outside = sched.settings.re_review_finish_outside_window;
        let max_rounds = sched.settings.re_review_max_rounds;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .max_w(px(760.))
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Review Auto-Approve & Re-Review"))
            .child(div().text_sm().text_color(theme.secondary).child(
                "Maximum merge risk level that unattended reviews may approve automatically after finishing. Unmet acceptance criteria and changes to agent instruction files (CLAUDE.md, AGENTS.md, etc.) still post as comments.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .children(crate::approve::RISK_LEVELS.into_iter().map(|(key, label, tip)| {
                        let on = current == key;
                        Self::button(format!("auto-approve-risk-{key}"), label, on, theme)
                            .tooltip(move |_, cx| cx.new(|_| Tooltip(tip.into())).into())
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                let mut sched = crate::schedule::Schedule::load();
                                sched.settings.auto_approve_max_risk = Some(key.to_string());
                                sched.save();
                                page.auto_approve_max_risk = Some(key.to_string());
                                cx.notify();
                            }))
                    })),
            )
            .child(div().text_xs().text_color(theme.secondary).child(desc))
            .child(div().text_xs().text_color(theme.tertiary).child(window_note))
            .child(div().mt_1().h(px(1.)).bg(theme.border))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Multi-Round Auto Re-Review"))
            .child(div().text_xs().text_color(theme.secondary).child(
                "When an unattended review posts a comment or requests changes, automatically re-review follow-up revisions until the PR is ready to approve.",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(140.)).flex_none().text_sm().text_color(theme.secondary).child("Re-review trigger"))
                    .children(crate::schedule::ReReviewTrigger::ALL.into_iter().enumerate().map(|(i, mode)| {
                        let on = trigger == mode;
                        Self::button(format!("rereview-trigger-{i}"), mode.label(), on, theme)
                            .tooltip(move |_, cx| cx.new(|_| Tooltip(mode.description().into())).into())
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                let mut sched = crate::schedule::Schedule::load();
                                sched.settings.re_review_trigger = mode;
                                sched.save();
                                cx.notify();
                            }))
                    })),
            )
            .child(div().text_xs().text_color(theme.secondary).child(trigger.description()))
            .when(trigger != crate::schedule::ReReviewTrigger::Off, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(140.)).flex_none().text_sm().text_color(theme.secondary).child("Settle timeout"))
                        .children([(0_u64, "Instant"), (30, "30s"), (60, "60s"), (120, "2 min"), (300, "5 min")].into_iter().enumerate().map(|(i, (secs, label))| {
                            let on = settle == secs;
                            Self::button(format!("rereview-settle-{i}"), label, on, theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                let mut sched = crate::schedule::Schedule::load();
                                sched.settings.re_review_settle_seconds = secs;
                                sched.save();
                                cx.notify();
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(140.)).flex_none().text_sm().text_color(theme.secondary).child("Window boundary"))
                        .child(Self::button("rereview-always-finish", "Always finish PR", finish_outside, theme).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            let mut sched = crate::schedule::Schedule::load();
                            sched.settings.re_review_finish_outside_window = true;
                            sched.save();
                            cx.notify();
                        })))
                        .child(Self::button("rereview-window-only", "Window hours only", !finish_outside, theme).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            let mut sched = crate::schedule::Schedule::load();
                            sched.settings.re_review_finish_outside_window = false;
                            sched.save();
                            cx.notify();
                        }))),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(140.)).flex_none().text_sm().text_color(theme.secondary).child("Max rounds"))
                        .children([(3_u32, "3"), (5, "5"), (10, "10"), (0, "Unlimited")].into_iter().enumerate().map(|(i, (rounds, label))| {
                            let on = max_rounds == rounds;
                            Self::button(format!("rereview-max-{i}"), label, on, theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                let mut sched = crate::schedule::Schedule::load();
                                sched.settings.re_review_max_rounds = rounds;
                                sched.save();
                                cx.notify();
                            }))
                        })),
                )
            })
    }

    fn agent_section(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = crate::agent::default_provider();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .max_w(px(760.))
            .pb_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Agent"))
            .child(div().text_sm().text_color(theme.secondary).child(
                "Which CLI new sessions, asks, plans, reviews and workflows start with on this Mac. Existing sessions stay on the agent they started with.",
            ))
            .child(
                div().flex().flex_row().gap_2().children(crate::agent::Provider::ALL.into_iter().map(|provider| {
                    let on = current == provider;
                    Self::button(format!("agent-provider-{}", provider.key()), provider.label(), on, theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        crate::agent::set_default_provider(provider);
                        cx.notify();
                    }))
                })),
            )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let body = if self.org.is_none() {
            div().text_sm().text_color(theme.secondary).child("Open a folder to choose an org.").into_any_element()
        } else {
            let selected = self.project().cloned();
            div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.work_prompt_section(&theme, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .max_w(px(760.))
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Projects"))
                        .child(div().text_sm().text_color(theme.secondary).child(
                            "A project is a harness and the code repos it's for. Its name and repos are kept in its harness; which harnesses are projects, and which is home, is this Mac's own. Home's harness also keeps the org's data: people's dates and time off, the working week, repos and people left out.",
                        ))
                        .when(self.loading && self.projects.is_empty(), |d| d.child(div().text_sm().text_color(theme.secondary).child("Reading the harnesses")))
                        .when(!self.projects.is_empty(), |d| d.child(self.projects_list(&theme, cx)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(Self::button("add-project", "Add Project", false, &theme).tooltip(|_, cx| cx.new(|_| Tooltip("Make one of the account's repos, or one typed as owner/name, a project's harness".into())).into()).on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.open_picker(Picking::Project, window, cx))))
                                .when(self.picking == Some(Picking::Project), |d| d.child(self.picker(Picking::Project, &theme, cx))),
                        )
                        .when_some(self.note.clone(), |d, (note, error)| d.child(div().text_sm().text_color(if error { theme.critical() } else { theme.secondary }).child(note)))
                        .when_some(selected, |d, project| d.child(self.details(&project, &theme, cx))),
                )
                .into_any_element()
        };
        div()
            .id("settings")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                let Some(target) = page.recording_shortcut else {
                    return;
                };
                cx.stop_propagation();
                if event.keystroke.key == "escape" {
                    page.recording_shortcut = None;
                    crate::dictate::set_recording_shortcut(false);
                    page.shortcut_note = None;
                    cx.notify();
                    return;
                }
                if let Some(shortcut) = crate::dictate::Shortcut::from_keystroke(&event.keystroke) {
                    page.set_dictate_shortcut(target, shortcut.canonical(), cx);
                } else {
                    page.shortcut_note = Some("Include ⌘, ⌥, or ⌃ with a key (or use a function key like F5/F6).".into());
                    cx.notify();
                }
            }))
            .size_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.fg)
            .p_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(self.agent_section(&theme, cx))
                    .child(self.auto_approve_section(&theme, cx))
                    .child(self.dictation_section(&theme, cx))
                    .child(self.sounds_section(&theme, cx))
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_repos_read_from_names_and_addresses() {
        assert_eq!(typed_repo("andrew-waters/gannin").as_deref(), Some("andrew-waters/gannin"));
        assert_eq!(typed_repo("https://github.com/ctrl-hub/clients.git").as_deref(), Some("ctrl-hub/clients"));
        assert_eq!(typed_repo("gannin"), None);
        assert_eq!(typed_repo("a/b c"), None);
    }
}
