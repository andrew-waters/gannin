//! Security › SBOM: software bill of materials and Kubernetes deployment
//! topology for the active project's harness, stored in top-level `sbom/`.
//!
//! - Reads `sbom/config.json`, `sbom/repos/*.json` and `sbom/deployments/*.json`
//!   via `harness_git::snapshot_prefix`.
//! - Scans every repo in `.gannin/project.json` (plus `config.extra_repos`)
//!   off the main thread using GitHub trees/blobs + GitHub Dependency Graph,
//!   links Kustomize/Helm images back to detected Go/JS apps, and asks before
//!   committing the updated `sbom/` files to the harness.

use crate::charts::Theme;
use crate::sbom::{
    self, Book, Component, ComponentKind, ContainerImage, CrossRepoDep, DepScope, DeploymentSbom, DeploymentTool, Ecosystem, Provenance, ProvenanceSource, RepoRole, RepoSbom, WorkloadDeployment,
};
use crate::sbom_scan;
use chrono::Utc;
use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, Focusable, FontWeight, Hsla, SharedString, Subscription, Window};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Repos,
    Dependencies,
    Deployments,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Repos, Tab::Dependencies, Tab::Deployments];

    fn title(self) -> &'static str {
        match self {
            Tab::Repos => "Repos & Apps",
            Tab::Dependencies => "Dependencies",
            Tab::Deployments => "Deployments",
        }
    }
}

/// Inline image-to-component mapping form on the Deployments tab.
struct MappingForm {
    image: String,
}

pub struct SbomPage {
    org: Option<String>,
    harness: Option<String>,
    book: Book,
    tab: Tab,
    selected_repo: Option<String>,
    expanded_components: HashSet<String>,
    expanded_deps: HashSet<String>,
    /// Filter on Dependencies tab.
    eco_filter: Option<Ecosystem>,
    drift_only: bool,
    /// Filter on Deployments tab.
    env_filter: Option<String>,
    search: Entity<editor::Editor>,
    /// Inline "Add Repo" form for `sbom/config.json` (`extra_repos`).
    adding_repo: bool,
    extra_repo_input: Entity<editor::Editor>,
    /// Inline image mapping editor on Deployments tab.
    mapping_form: Option<MappingForm>,
    mapping_input: Entity<editor::Editor>,
    loading: bool,
    scanning: bool,
    scan_stage: Option<String>,
    saving: bool,
    error: Option<String>,
    note: Option<(String, bool)>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl SbomPage {
    pub fn new(org: Option<String>, harness: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let make_editor = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = editor::Editor::single_line(window, cx);
                editor.set_placeholder_text(placeholder, window, cx);
                editor
            })
        };
        let search = make_editor("Filter repos, packages, images or workloads", window, cx);
        let extra_repo_input = make_editor("owner/repo (e.g. ctrl-hub/infra.k8s)", window, cx);
        let mapping_input = make_editor("component id (owner/repo:path) or third-party", window, cx);
        let notify = |_: &mut Self, _: Entity<editor::Editor>, event: &editor::EditorEvent, cx: &mut Context<Self>| {
            if matches!(event, editor::EditorEvent::BufferEdited) {
                cx.notify();
            }
        };
        let subscriptions = vec![
            cx.subscribe(&search, notify),
            cx.subscribe(&extra_repo_input, notify),
            cx.subscribe(&mapping_input, notify),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            org,
            harness,
            book: Book::default(),
            tab: Tab::Repos,
            selected_repo: None,
            expanded_components: HashSet::new(),
            expanded_deps: HashSet::new(),
            eco_filter: None,
            drift_only: false,
            env_filter: None,
            search,
            adding_repo: false,
            extra_repo_input,
            mapping_form: None,
            mapping_input,
            loading: false,
            scanning: false,
            scan_stage: None,
            saving: false,
            error: None,
            note: None,
            generation: 0,
            _subscriptions: subscriptions,
        };
        page.reload(cx);
        page
    }

    pub fn set_context(&mut self, org: Option<String>, harness: Option<String>, cx: &mut Context<Self>) {
        if org == self.org && harness == self.harness {
            return;
        }
        self.org = org;
        self.harness = harness;
        self.selected_repo = None;
        self.expanded_components.clear();
        self.expanded_deps.clear();
        self.adding_repo = false;
        self.mapping_form = None;
        self.note = None;
        self.error = None;
        self.book = Book::default();
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else {
            self.loading = false;
            cx.notify();
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let loaded = cx.background_executor().spawn(async move { sbom::load(&org, &harness) }).await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.loading = false;
                match loaded {
                    Ok(book) => {
                        page.error = None;
                        page.book = book;
                        let targets = page.book.target_repos();
                        if page.selected_repo.as_ref().is_none_or(|r| !targets.iter().any(|t| t.eq_ignore_ascii_case(r)) && page.book.repo(r).is_none()) {
                            page.selected_repo = targets.first().cloned().or_else(|| page.book.repos.first().map(|r| r.repo.clone()));
                        }
                    }
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: - Actions (Scan & Config writes)

    fn start_scan(&mut self, only_repo: Option<String>, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else { return };
        if self.scanning {
            return;
        }
        let repos_to_scan: Vec<String> = match only_repo {
            Some(r) => vec![r],
            None => self.book.target_repos(),
        };
        if repos_to_scan.is_empty() {
            self.note = Some(("No repositories configured in .gannin/project.json or sbom/config.json. Add one first.".into(), true));
            cx.notify();
            return;
        }
        let title = if repos_to_scan.len() == 1 {
            format!("Scan {} for SBOM?", repos_to_scan[0])
        } else {
            format!("Scan {} repositories for SBOM?", repos_to_scan.len())
        };
        let detail = format!(
            "Reads default-branch manifests, lockfiles (Go, JS/pnpm), Kustomize/Helm files and GitHub's Dependency Graph, then commits updated files to {harness} under sbom/."
        );
        let answer = window.prompt(gpui::PromptLevel::Info, &title, Some(&detail), &["Scan & Commit", "Cancel"], cx);

        let config = self.book.config.clone();
        let existing_repos: HashMap<String, RepoSbom> = self.book.repos.iter().map(|r| (r.repo.to_lowercase(), r.clone())).collect();
        let existing_deploys: HashMap<String, DeploymentSbom> = self.book.deployments.iter().map(|d| (d.repo.to_lowercase(), d.clone())).collect();
        let write_readme = !self.book.has_readme;

        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let Some(token) = crate::auth::token() else {
                let _ = this.update(cx, |page, cx| {
                    page.note = Some(("Sign in to GitHub first.".into(), true));
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |page, cx| {
                page.scanning = true;
                page.scan_stage = Some(format!("Scanning 0/{}", repos_to_scan.len()));
                page.note = None;
                cx.notify();
            });

            let mut all_repos_map = existing_repos.clone();
            let mut all_deploys_map = existing_deploys.clone();
            let mut changed_repos: Vec<RepoSbom> = Vec::new();
            let mut changed_deploy_keys: HashSet<String> = HashSet::new();
            let mut errors: Vec<String> = Vec::new();
            let mut unchanged_count = 0usize;

            let total = repos_to_scan.len();
            for (idx, repo) in repos_to_scan.iter().enumerate() {
                let _ = this.update(cx, |page, cx| {
                    page.scan_stage = Some(format!("Scanning {}/{total}: {repo}", idx + 1));
                    cx.notify();
                });
                let key = repo.to_lowercase();
                let prev = all_repos_map.get(&key).cloned();
                let prev_dep = all_deploys_map.get(&key).cloned();
                let (tok, r, cfg) = (token.clone(), repo.clone(), config.clone());
                let res = cx.background_executor().spawn(async move { sbom_scan::scan_repo(&tok, &r, &cfg, prev.as_ref(), prev_dep.as_ref(), force) }).await;
                match res {
                    Ok(outcome) => {
                        if outcome.unchanged {
                            unchanged_count += 1;
                        } else {
                            all_repos_map.insert(key.clone(), outcome.repo_sbom.clone());
                            changed_repos.push(outcome.repo_sbom);
                            if let Some(dep) = outcome.deployment_sbom {
                                all_deploys_map.insert(key.clone(), dep);
                                changed_deploy_keys.insert(key);
                            }
                        }
                    }
                    Err(e) => errors.push(format!("{repo}: {e}")),
                }
            }

            // Re-link all deployments against the full set of code components so new apps link immediately.
            let all_repos_vec: Vec<RepoSbom> = all_repos_map.values().cloned().collect();
            let mut all_deploys_vec: Vec<DeploymentSbom> = all_deploys_map.values().cloned().collect();
            sbom::link_deployments(&mut all_deploys_vec, &all_repos_vec, &config);

            let changed_deploys: Vec<DeploymentSbom> = all_deploys_vec
                .iter()
                .filter(|d| {
                    let k = d.repo.to_lowercase();
                    changed_deploy_keys.contains(&k) || existing_deploys.get(&k).is_some_and(|old| old != *d)
                })
                .cloned()
                .collect();

            if changed_repos.is_empty() && changed_deploys.is_empty() && !write_readme {
                let _ = this.update(cx, |page, cx| {
                    page.scanning = false;
                    page.scan_stage = None;
                    let msg = if !errors.is_empty() {
                        format!("Scan failed: {}", errors.join("; "))
                    } else {
                        format!("All {unchanged_count} repos are already up to date at their default branch head.")
                    };
                    page.note = Some((msg, !errors.is_empty()));
                    cx.notify();
                });
                return;
            }

            let _ = this.update(cx, |page, cx| {
                page.scan_stage = Some(format!("Committing {} files to {harness}", changed_repos.len() + changed_deploys.len()));
                cx.notify();
            });

            let commit_res = cx
                .background_executor()
                .spawn({
                    let (org, harness, cr, cd) = (org.clone(), harness.clone(), changed_repos.clone(), changed_deploys.clone());
                    async move { sbom::save_scan(&org, &harness, &cr, &cd, write_readme) }
                })
                .await;

            let _ = this.update(cx, |page, cx| {
                page.scanning = false;
                page.scan_stage = None;
                match commit_res {
                    Ok(pull) => {
                        let mut summary = format!("Updated {} repo(s)", changed_repos.len());
                        if !changed_deploys.is_empty() {
                            summary.push_str(&format!(" and {} k8s deployment repo(s)", changed_deploys.len()));
                        }
                        if unchanged_count > 0 {
                            summary.push_str(&format!(" ({unchanged_count} unchanged)"));
                        }
                        if !errors.is_empty() {
                            summary.push_str(&format!(" · {} failed: {}", errors.len(), errors.join("; ")));
                        }
                        let msg = match pull {
                            Some(url) => format!("{summary}. Opened PR on {harness}: {url}"),
                            None => format!("{summary} in {harness}."),
                        };
                        page.note = Some((msg, !errors.is_empty()));
                        page.reload(cx);
                    }
                    Err(e) => {
                        page.note = Some((format!("Scan finished but couldn't commit to {harness}: {e}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_extra_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else { return };
        let typed = self.extra_repo_input.read(cx).text(cx).trim().to_string();
        let parts: Vec<&str> = typed.split('/').collect();
        if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
            self.note = Some(("Enter a repository as owner/name (e.g. ctrl-hub/infra.k8s).".into(), true));
            cx.notify();
            return;
        }
        let mut config = self.book.config.clone();
        if !config.extra_repos.iter().any(|r| r.eq_ignore_ascii_case(&typed)) {
            config.extra_repos.push(typed.clone());
            config.extra_repos.sort_by_key(|r| r.to_lowercase());
        }
        config.excluded_repos.retain(|r| !r.eq_ignore_ascii_case(&typed));

        let detail = format!("Commits {} to {harness} with {typed} added to extra_repos.", sbom::CONFIG_PATH);
        let answer = window.prompt(gpui::PromptLevel::Info, &format!("Add {typed} to SBOM?"), Some(&detail), &["Commit", "Cancel"], cx);
        let write_readme = !self.book.has_readme;

        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.saving = true;
                page.note = None;
                cx.notify();
            });
            let res = cx
                .background_executor()
                .spawn({
                    let (org, harness, cfg, repo) = (org.clone(), harness.clone(), config.clone(), typed.clone());
                    async move { sbom::save_config(&org, &harness, &cfg, &[], write_readme, &format!("Add {repo} to SBOM config")) }
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                page.saving = false;
                match res {
                    Ok(pull) => {
                        page.adding_repo = false;
                        page.selected_repo = Some(typed.clone());
                        page.note = Some((
                            match pull {
                                Some(url) => format!("Added {typed} in a PR: {url}"),
                                None => format!("Added {typed} to {} — click Scan Project to inspect it.", sbom::CONFIG_PATH),
                            },
                            false,
                        ));
                        page.reload(cx);
                    }
                    Err(e) => page.note = Some((format!("Couldn't save {}: {e}", sbom::CONFIG_PATH), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_image_mapping(&mut self, image: String, target: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else { return };
        let target = target.trim().to_string();
        if target.is_empty() {
            self.note = Some(("Enter a component ID (owner/repo:path) or \"third-party\".".into(), true));
            cx.notify();
            return;
        }
        let mut config = self.book.config.clone();
        config.image_mappings.insert(image.clone(), target.clone());
        let mut updated_deployments = self.book.deployments.clone();
        sbom::link_deployments(&mut updated_deployments, &self.book.repos, &config);
        let changed_deployments: Vec<DeploymentSbom> = updated_deployments
            .into_iter()
            .filter(|d| self.book.deployments.iter().find(|old| old.repo == d.repo).is_none_or(|old| old != d))
            .collect();

        let detail = format!("Maps {image} → {target} in {} and updates linked deployments in {harness}.", sbom::CONFIG_PATH);
        let answer = window.prompt(gpui::PromptLevel::Info, "Save image mapping?", Some(&detail), &["Commit", "Cancel"], cx);
        let write_readme = !self.book.has_readme;

        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.saving = true;
                page.note = None;
                cx.notify();
            });
            let res = cx
                .background_executor()
                .spawn({
                    let (org, harness, cfg, deps, img, tgt) = (org.clone(), harness.clone(), config.clone(), changed_deployments.clone(), image.clone(), target.clone());
                    async move { sbom::save_config(&org, &harness, &cfg, &deps, write_readme, &format!("Map container image {img} -> {tgt}")) }
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                page.saving = false;
                match res {
                    Ok(pull) => {
                        page.mapping_form = None;
                        page.note = Some((
                            match pull {
                                Some(url) => format!("Saved mapping in PR: {url}"),
                                None => format!("Mapped {image} → {target}."),
                            },
                            false,
                        ));
                        page.reload(cx);
                    }
                    Err(e) => page.note = Some((format!("Couldn't save mapping: {e}"), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: - Shared UI primitives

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

    fn pill(label: impl Into<SharedString>, color: Hsla) -> gpui::Div {
        div().flex_none().px_1p5().rounded_full().text_xs().bg(color.opacity(0.15)).text_color(color).child(label.into())
    }

    fn eco_color(eco: Ecosystem, theme: &Theme) -> Hsla {
        match eco {
            Ecosystem::Go => theme.blue(),
            Ecosystem::Npm => theme.orange(),
            Ecosystem::Oci => theme.good(),
            Ecosystem::Helm => theme.selected,
            Ecosystem::GithubActions => theme.star(),
            Ecosystem::Other => theme.neutral(),
        }
    }

    fn prov_color(source: ProvenanceSource, theme: &Theme) -> Hsla {
        match source {
            ProvenanceSource::Manifest => theme.blue(),
            ProvenanceSource::Lockfile => theme.good(),
            ProvenanceSource::GithubDependencyGraph => theme.star(),
            ProvenanceSource::Kustomize => theme.selected,
            ProvenanceSource::Helm => theme.orange(),
            ProvenanceSource::Dockerfile => theme.good(),
            ProvenanceSource::Manual => theme.secondary,
            ProvenanceSource::Agent => theme.star(),
        }
    }

    fn role_color(role: RepoRole, theme: &Theme) -> Hsla {
        match role {
            RepoRole::Code => theme.blue(),
            RepoRole::Monorepo => theme.orange(),
            RepoRole::K8sInfra => theme.good(),
            RepoRole::Mixed => theme.selected,
            RepoRole::Unknown => theme.neutral(),
        }
    }

    fn env_color(env: &str, theme: &Theme) -> Hsla {
        match env {
            "prod" | "production" => theme.critical(),
            "staging" | "stage" => theme.orange(),
            "dev" | "development" => theme.blue(),
            _ => theme.good(),
        }
    }

    fn prov_badges(provs: &[Provenance], theme: &Theme) -> gpui::Div {
        let mut unique: Vec<ProvenanceSource> = Vec::new();
        for p in provs {
            if !unique.contains(&p.source) {
                unique.push(p.source);
            }
        }
        div().flex().flex_row().flex_wrap().gap_1().children(unique.into_iter().map(|s| Self::pill(s.label(), Self::prov_color(s, theme))))
    }

    fn ago(at: chrono::DateTime<Utc>) -> String {
        let now = Utc::now();
        let mins = (now - at).num_minutes();
        match mins {
            i64::MIN..=0 => "just now".into(),
            1 => "1m ago".into(),
            2..=59 => format!("{mins}m ago"),
            60..=1439 => format!("{}h ago", mins / 60),
            _ => crate::format::relative_date(at, now),
        }
    }

    // MARK: - Tab 1: Repos & Apps

    fn repos_view(&self, query: &str, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut all_names: Vec<String> = self.book.target_repos();
        for r in &self.book.repos {
            if !all_names.iter().any(|n| n.eq_ignore_ascii_case(&r.repo)) {
                all_names.push(r.repo.clone());
            }
        }
        all_names.sort_by_key(|n| n.to_lowercase());

        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let visible_repos: Vec<String> = all_names
            .into_iter()
            .filter(|name| {
                if words.is_empty() {
                    return true;
                }
                let mut hay = name.to_lowercase();
                if let Some(sbom) = self.book.repo(name) {
                    for c in &sbom.components {
                        hay.push(' ');
                        hay.push_str(&c.name.to_lowercase());
                        hay.push(' ');
                        hay.push_str(&c.path.to_lowercase());
                        for f in &c.frameworks {
                            hay.push(' ');
                            hay.push_str(&f.to_lowercase());
                        }
                    }
                }
                words.iter().all(|w| hay.contains(w))
            })
            .collect();

        if visible_repos.is_empty() {
            return div()
                .text_sm()
                .text_color(theme.secondary)
                .child(if query.is_empty() {
                    "No repositories in this project yet. Add repos in Settings or click Add Repo above."
                } else {
                    "No repositories match that filter."
                })
                .into_any_element();
        }

        let selected_name = self
            .selected_repo
            .as_ref()
            .filter(|sel| visible_repos.iter().any(|r| r.eq_ignore_ascii_case(sel)))
            .cloned()
            .or_else(|| visible_repos.first().cloned());

        let left = div()
            .w(px(330.))
            .flex_none()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .children(visible_repos.iter().enumerate().map(|(i, repo_name)| {
                let is_sel = selected_name.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(repo_name));
                let sbom = self.book.repo(repo_name);
                let envs = self.book.environments_for_repo(repo_name);
                let short = repo_name.split('/').last().unwrap_or(repo_name).to_string();
                let pick = repo_name.clone();
                div()
                    .id(("sbom-repo", i))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.selected_repo = Some(pick.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(short))
                            .when_some(sbom, |d, s| d.child(Self::pill(s.role.title(), Self::role_color(s.role, theme))))
                            .when(sbom.is_none(), |d| d.child(Self::pill("Not scanned", theme.neutral()))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .text_xs()
                            .text_color(theme.secondary)
                            .map(|d| match sbom {
                                Some(s) => {
                                    let deploy = self.book.deployments.iter().find(|dep| dep.repo.eq_ignore_ascii_case(repo_name));
                                    let mut summary = format!("{} components · {} deps", s.components.len(), s.total_dependencies());
                                    if let Some(dep) = deploy {
                                        summary.push_str(&format!(" · {} workloads", dep.workloads.len()));
                                    }
                                    d.child(summary)
                                }
                                None => d.child(repo_name.clone()),
                            })
                            .children(envs.into_iter().map(|e| Self::pill(e.clone(), Self::env_color(&e, theme)))),
                    )
            }));

        let right = match selected_name {
            Some(ref name) => match self.book.repo(name) {
                Some(sbom) => self.repo_detail(sbom, theme, cx).into_any_element(),
                None => {
                    let scan_one = name.clone();
                    div()
                        .flex_1()
                        .min_w_0()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                        .child(div().text_sm().text_color(theme.secondary).child("This repository hasn't been scanned into sbom/ yet."))
                        .child(
                            div().flex().flex_row().child(
                                Self::button("scan-this-repo", "Scan Repository", true, theme)
                                    .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.start_scan(Some(scan_one.clone()), true, window, cx))),
                            ),
                        )
                        .into_any_element()
                }
            },
            None => div().into_any_element(),
        };

        div().flex().flex_row().items_start().gap_4().child(left).child(right).into_any_element()
    }

    fn repo_detail(&self, sbom: &RepoSbom, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let short_commit: String = sbom.commit.chars().take(7).collect();
        let rescan_repo = sbom.repo.clone();
        let deploy = self.book.deployments.iter().find(|d| d.repo.eq_ignore_ascii_case(&sbom.repo));
        let going = self.scanning;

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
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
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(sbom.repo.clone()))
                                    .child(Self::pill(sbom.role.title(), Self::role_color(sbom.role, theme))),
                            )
                            .child(div().text_xs().text_color(theme.secondary).child(format!(
                                "{} @ {} · scanned {} · GitHub SBOM: {}",
                                sbom.branch,
                                short_commit,
                                Self::ago(sbom.scanned_at),
                                sbom.github_dependency_graph.as_deref().unwrap_or("not checked")
                            ))),
                    )
                    .child(
                        Self::button("rescan-one", if going { "Scanning…" } else { "Rescan" }, false, theme)
                            .when(going, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.start_scan(Some(rescan_repo.clone()), true, window, cx))),
                    ),
            )
            .when(!sbom.warnings.is_empty(), |d| {
                d.child(
                    div()
                        .p_2p5()
                        .rounded_md()
                        .bg(theme.orange().opacity(0.12))
                        .text_xs()
                        .text_color(theme.orange())
                        .children(sbom.warnings.iter().cloned().map(|w| div().child(w))),
                )
            })
            .when_some(deploy, |d, dep| {
                d.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.tile)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(Self::pill("K8s Repo", theme.good()))
                        .child(div().flex_1().text_sm().child(format!("{} workloads / charts detected in this repository.", dep.workloads.len())))
                        .child(
                            Self::button("jump-deployments", "View Deployments", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                page.tab = Tab::Deployments;
                                cx.notify();
                            })),
                        ),
                )
            })
            .when(sbom.components.is_empty() && deploy.is_none(), |d| {
                d.child(div().text_sm().text_color(theme.secondary).child("No Go, JS/TS or Kubernetes manifests detected in this repo."))
            })
            .children(sbom.components.iter().enumerate().map(|(i, comp)| self.component_card(i, comp, theme, cx)))
    }

    fn component_card(&self, idx: usize, comp: &Component, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.expanded_components.contains(&comp.id) || comp.dependencies.len() <= 12;
        let toggle_id = comp.id.clone();
        let envs = self.book.environments_for_component(&comp.id);

        div()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                div()
                    .id(("sbom-comp", idx))
                    .px_3()
                    .py_2()
                    .bg(theme.tile)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        if !page.expanded_components.remove(&toggle_id) {
                            page.expanded_components.insert(toggle_id.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(comp.name.clone()))
                            .child(Self::pill(comp.kind.title(), if comp.kind == ComponentKind::Application { theme.good() } else { theme.neutral() }))
                            .child(Self::pill(comp.ecosystem.title(), Self::eco_color(comp.ecosystem, theme)))
                            .children(comp.frameworks.iter().map(|f| Self::pill(f.clone(), theme.secondary)))
                            .children(envs.into_iter().map(|e| Self::pill(format!("deployed: {e}"), Self::env_color(&e, theme))))
                            .child(div().flex_1())
                            .child(div().text_xs().text_color(theme.secondary).child(format!("{} direct deps {}", comp.dependencies.len(), if open { "▾" } else { "▸" }))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.secondary)
                            .when(!comp.path.is_empty(), |d| d.child(comp.path.clone()))
                            .when_some(comp.runtime.clone(), |d, rt| d.child(format!("runtime: {rt}")))
                            .when(!comp.base_images.is_empty(), |d| d.child(format!("base: {}", comp.base_images.join(", "))))
                            .when(!comp.internal_dependencies.is_empty(), |d| d.child(format!("internal: {}", comp.internal_dependencies.join(", ")))),
                    ),
            )
            .when(open && !comp.dependencies.is_empty(), |d| {
                d.child(
                    div().flex().flex_col().children(comp.dependencies.iter().enumerate().map(|(di, dep)| {
                        let ver = match (&dep.declared, &dep.resolved) {
                            (Some(decl), Some(res)) if decl.trim_start_matches('v') != res.trim_start_matches('v') => format!("{res} (declared {decl})"),
                            (_, Some(res)) => res.clone(),
                            (Some(decl), None) => decl.clone(),
                            (None, None) => "—".into(),
                        };
                        div()
                            .px_3()
                            .py_1()
                            .when(di > 0, |d| d.border_t_1().border_color(theme.grid))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(div().flex_1().min_w_0().truncate().text_color(theme.fg).child(dep.name.clone()))
                            .child(div().flex_none().text_color(theme.secondary).child(ver))
                            .when_some(dep.version_conflict.clone(), |d, c| d.child(Self::pill(format!("conflict: {c}"), theme.critical())))
                            .when(dep.scope != DepScope::Runtime, |d| d.child(Self::pill(dep.scope.label(), theme.neutral())))
                            .child(Self::prov_badges(&dep.provenance, theme))
                    })),
                )
            })
    }

    // MARK: - Tab 2: Cross-Repo Dependencies

    fn dependencies_view(&self, query: &str, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.book.cross_repo_dependencies();
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let filtered: Vec<CrossRepoDep> = all
            .into_iter()
            .filter(|d| self.eco_filter.is_none_or(|e| d.ecosystem == e))
            .filter(|d| !self.drift_only || d.has_drift || d.has_conflict)
            .filter(|d| {
                if words.is_empty() {
                    return true;
                }
                let mut hay = format!("{} {} {}", d.name, d.ecosystem.title(), d.versions.join(" ")).to_lowercase();
                for u in &d.uses {
                    hay.push(' ');
                    hay.push_str(&u.repo.to_lowercase());
                    hay.push(' ');
                    hay.push_str(&u.component_name.to_lowercase());
                }
                words.iter().all(|w| hay.contains(w))
            })
            .collect();

        let eco_pills = [None, Some(Ecosystem::Go), Some(Ecosystem::Npm), Some(Ecosystem::GithubActions), Some(Ecosystem::Other)];

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .children(eco_pills.into_iter().enumerate().map(|(i, eco)| {
                        let active = self.eco_filter == eco;
                        let label = eco.map(|e| e.title()).unwrap_or("All ecosystems");
                        Self::button(format!("eco-{i}"), label, active, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.eco_filter = eco;
                            cx.notify();
                        }))
                    }))
                    .child(Self::button("drift-toggle", "Version drift only", self.drift_only, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.drift_only = !page.drift_only;
                        cx.notify();
                    })))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.secondary).child(format!("{} packages", filtered.len()))),
            )
            .when(filtered.is_empty(), |d| {
                d.child(div().text_sm().text_color(theme.secondary).child("No dependencies match the current filter."))
            })
            .when(!filtered.is_empty(), |d| {
                d.child(
                    div()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .children(filtered.iter().take(300).enumerate().map(|(i, dep)| {
                            let key = format!("{}:{}", dep.ecosystem.purl_type(), dep.name);
                            let open = self.expanded_deps.contains(&key);
                            let toggle = key.clone();
                            div()
                                .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                                .child(
                                    div()
                                        .id(("sbom-dep", i))
                                        .px_3()
                                        .py_2()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.row_selected))
                                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                            if !page.expanded_deps.remove(&toggle) {
                                                page.expanded_deps.insert(toggle.clone());
                                            }
                                            cx.notify();
                                        }))
                                        .child(div().w(px(10.)).text_xs().text_color(theme.secondary).child(if open { "▾" } else { "▸" }))
                                        .child(Self::pill(dep.ecosystem.title(), Self::eco_color(dep.ecosystem, theme)))
                                        .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(dep.name.clone()))
                                        .when(dep.has_drift, |d| d.child(Self::pill(format!("{} versions", dep.versions.len()), theme.orange())))
                                        .when(dep.has_conflict, |d| d.child(Self::pill("source conflict", theme.critical())))
                                        .children(dep.versions.iter().take(3).map(|v| Self::pill(v.clone(), if dep.has_drift { theme.orange() } else { theme.secondary })))
                                        .child(div().flex().flex_row().gap_1().children(dep.sources.iter().map(|s| Self::pill(s.label(), Self::prov_color(*s, theme)))))
                                        .child(div().w(px(64.)).flex_none().text_xs().text_color(theme.secondary).child(format!("{} use{}", dep.uses.len(), if dep.uses.len() == 1 { "" } else { "s" }))),
                                )
                                .when(open, |d| {
                                    d.child(div().px_3().pb_2().pl(px(28.)).flex().flex_col().gap_1().children(dep.uses.iter().map(|u| {
                                        let ver = u.resolved.as_deref().or(u.declared.as_deref()).unwrap_or("—").to_string();
                                        let files: Vec<String> = u.provenance.iter().filter_map(|p| p.file.clone()).collect();
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_2()
                                            .text_xs()
                                            .child(div().font_weight(FontWeight::MEDIUM).child(u.component_id.clone()))
                                            .child(Self::pill(ver, theme.secondary))
                                            .when(u.scope != DepScope::Runtime, |d| d.child(Self::pill(u.scope.label(), theme.neutral())))
                                            .children(u.environments.iter().map(|e| Self::pill(e.clone(), Self::env_color(e, theme))))
                                            .when_some(u.version_conflict.clone(), |d, c| d.child(Self::pill(c, theme.critical())))
                                            .child(Self::prov_badges(&u.provenance, theme))
                                            .when(!files.is_empty(), |d| d.child(div().text_color(theme.secondary).child(files.join(", "))))
                                    })))
                                })
                        })),
                )
            })
    }

    // MARK: - Tab 3: Kubernetes Deployments

    fn deployments_view(&self, query: &str, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if self.book.deployments.is_empty() {
            return div()
                .text_sm()
                .text_color(theme.secondary)
                .child("No Kubernetes deployments scanned yet. Include your k8s repo (e.g. ctrl-hub/infra.k8s) via project.json or Add Repo, then click Scan Project.")
                .into_any_element();
        }

        let mut envs: BTreeSet<String> = BTreeSet::new();
        for dep in &self.book.deployments {
            for w in &dep.workloads {
                envs.insert(w.environment.clone().unwrap_or_else(|| "default".into()));
            }
        }
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();

        let mut rows: Vec<(&DeploymentSbom, &WorkloadDeployment)> = Vec::new();
        for dep in &self.book.deployments {
            for w in &dep.workloads {
                let env_name = w.environment.as_deref().unwrap_or("default");
                if let Some(ref f) = self.env_filter {
                    if env_name != f {
                        continue;
                    }
                }
                if !words.is_empty() {
                    let mut hay = format!("{} {} {} {} {} {}", dep.repo, w.name, w.kind, w.path, env_name, w.namespace.as_deref().unwrap_or("")).to_lowercase();
                    for img in &w.images {
                        hay.push(' ');
                        hay.push_str(&img.display_ref().to_lowercase());
                        if let Some(link) = &img.linked_component {
                            hay.push(' ');
                            hay.push_str(&link.to_lowercase());
                        }
                    }
                    for ch in &w.charts {
                        hay.push(' ');
                        hay.push_str(&ch.name.to_lowercase());
                    }
                    if !words.iter().all(|w| hay.contains(w)) {
                        continue;
                    }
                }
                rows.push((dep, w));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(Self::button("env-all", "All environments", self.env_filter.is_none(), theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.env_filter = None;
                        cx.notify();
                    })))
                    .children(envs.into_iter().enumerate().map(|(i, env)| {
                        let active = self.env_filter.as_deref() == Some(env.as_str());
                        let pick = env.clone();
                        Self::button(format!("env-{i}"), env, active, theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.env_filter = Some(pick.clone());
                            cx.notify();
                        }))
                    }))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.secondary).child(format!("{} workloads", rows.len()))),
            )
            .when_some(self.mapping_form.as_ref(), |d, form| {
                let img = form.image.clone();
                let img_third = form.image.clone();
                let suggestions = self.book.all_component_ids();
                d.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.selected)
                        .bg(theme.tile)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("Map container image: {}", form.image)))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(360.)).px_2().py_1().rounded_md().bg(theme.bg).border_1().border_color(theme.border).child(self.mapping_input.clone()))
                                .child(
                                    Self::button("save-map", "Save Mapping", true, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                        let target = page.mapping_input.read(cx).text(cx);
                                        page.save_image_mapping(img.clone(), target, window, cx);
                                    })),
                                )
                                .child(
                                    Self::button("mark-third-party", "Mark Third-Party", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                        page.save_image_mapping(img_third.clone(), "third-party".into(), window, cx);
                                    })),
                                )
                                .child(Self::button("cancel-map", "Cancel", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    page.mapping_form = None;
                                    cx.notify();
                                }))),
                        )
                        .when(!suggestions.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(div().text_xs().text_color(theme.secondary).child("Components:"))
                                    .children(suggestions.into_iter().take(10).enumerate().map(|(si, cid)| {
                                        let pick = cid.clone();
                                        Self::button(format!("pick-comp-{si}"), cid, false, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                            page.mapping_input.update(cx, |e, cx| e.set_text(pick.clone(), window, cx));
                                            cx.notify();
                                        }))
                                    })),
                            )
                        }),
                )
            })
            .children(rows.into_iter().enumerate().map(|(i, (dep, w))| self.workload_card(i, dep, w, theme, cx)))
            .into_any_element()
    }

    fn workload_card(&self, idx: usize, dep: &DeploymentSbom, w: &WorkloadDeployment, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let env = w.environment.as_deref().unwrap_or("default");
        div()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .bg(theme.tile)
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(w.name.clone()))
                    .child(Self::pill(w.kind.clone(), theme.neutral()))
                    .child(Self::pill(w.tool.title(), if w.tool == DeploymentTool::Kustomize { theme.selected } else { theme.orange() }))
                    .child(Self::pill(env.to_string(), Self::env_color(env, theme)))
                    .when_some(w.namespace.clone(), |d, ns| d.child(div().text_xs().text_color(theme.secondary).child(format!("ns: {ns}"))))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.secondary).child(format!("{} · {}", dep.repo, w.path))),
            )
            .children(w.images.iter().enumerate().map(|(ii, img)| self.image_row(idx * 100 + ii, img, theme, cx)))
            .children(w.charts.iter().map(|ch| {
                div()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(theme.grid)
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .text_xs()
                    .child(Self::pill("chart", theme.orange()))
                    .child(div().font_weight(FontWeight::MEDIUM).child(ch.name.clone()))
                    .when_some(ch.version.clone(), |d, v| d.child(Self::pill(v, theme.secondary)))
                    .when_some(ch.repository.clone(), |d, r| d.child(div().text_color(theme.secondary).child(r)))
                    .child(div().flex_1())
                    .child(Self::prov_badges(&ch.provenance, theme))
            }))
    }

    fn image_row(&self, key: usize, img: &ContainerImage, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let map_img = img.image.clone();
        let current_link = img.linked_component.clone().unwrap_or_default();
        div()
            .px_3()
            .py_1p5()
            .border_t_1()
            .border_color(theme.grid)
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_xs()
            .when_some(img.container.clone(), |d, c| d.child(div().text_color(theme.secondary).child(format!("{c}:"))))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(img.display_ref()))
            .map(|d| match img.linked_component.as_deref() {
                Some("third-party") => d.child(Self::pill("third-party", theme.neutral())),
                Some(comp_id) => d.child(Self::pill(format!("→ {comp_id}"), theme.good())),
                None => d.child(Self::pill("unmapped", theme.orange())),
            })
            .child(Self::prov_badges(&img.provenance, theme))
            .child(Self::button(format!("map-img-{key}"), "Map", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                page.mapping_form = Some(MappingForm { image: map_img.clone() });
                page.mapping_input.update(cx, |e, cx| e.set_text(current_link.clone(), window, cx));
                window.focus(&page.mapping_input.focus_handle(cx), cx);
                cx.notify();
            })))
    }
}

impl Render for SbomPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let message = |text: String| div().text_sm().text_color(theme.secondary).child(text).into_any_element();
        let query = self.search.read(cx).text(cx);

        let body = match (&self.org, &self.harness) {
            (None, _) => message("Open a folder to choose an org.".into()),
            (_, None) => message("SBOM files are kept in a project's harness under sbom/. Add a project in Settings first.".into()),
            (Some(_), Some(harness)) => {
                let target_count = self.book.target_repos().len();
                let dep_count = self.book.cross_repo_dependencies().len();
                let workload_count: usize = self.book.deployments.iter().map(|d| d.workloads.len()).sum();
                let going = self.scanning;

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_3()
                            .child(div().flex_1().text_sm().text_color(theme.secondary).child(format!(
                                "Apps, direct dependencies (with lockfile-resolved versions & provenance) and Kubernetes deployments (Kustomize & Helm) for {harness}, kept in top-level sbom/."
                            )))
                            .child(Self::button("sbom-add-repo", "Add Repo", false, &theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                page.adding_repo = !page.adding_repo;
                                if page.adding_repo {
                                    page.extra_repo_input.update(cx, |e, cx| e.set_text(String::new(), window, cx));
                                    window.focus(&page.extra_repo_input.focus_handle(cx), cx);
                                }
                                cx.notify();
                            })))
                            .child(
                                Self::button("sbom-force", "Force Rescan", false, &theme)
                                    .when(going, |d| d.opacity(0.5))
                                    .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.start_scan(None, true, window, cx))),
                            )
                            .child(
                                Self::button("sbom-scan", if going { "Scanning…" } else { "Scan Project" }, !going, &theme)
                                    .when(going, |d| d.opacity(0.5))
                                    .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.start_scan(None, false, window, cx))),
                            ),
                    )
                    .when(self.adding_repo, |d| {
                        d.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.tile)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().w(px(320.)).px_2().py_1().rounded_md().bg(theme.bg).border_1().border_color(theme.border).child(self.extra_repo_input.clone()))
                                .child(
                                    Self::button("commit-extra-repo", if self.saving { "Saving…" } else { "Save to sbom/config.json" }, true, &theme)
                                        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.save_extra_repo(window, cx))),
                                )
                                .child(Self::button("cancel-extra-repo", "Cancel", false, &theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                                    page.adding_repo = false;
                                    cx.notify();
                                }))),
                        )
                    })
                    .when_some(self.scan_stage.clone(), |d, stage| d.child(div().text_sm().text_color(theme.blue()).child(stage)))
                    .when_some(self.note.clone(), |d, (note, err)| d.child(div().text_sm().text_color(if err { theme.critical() } else { theme.secondary }).child(note)))
                    .when_some(self.error.clone(), |d, err| d.child(div().text_sm().text_color(theme.critical()).child(err)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .children(Tab::ALL.into_iter().enumerate().map(|(i, tab)| {
                                let count = match tab {
                                    Tab::Repos => target_count.max(self.book.repos.len()),
                                    Tab::Dependencies => dep_count,
                                    Tab::Deployments => workload_count,
                                };
                                let label = format!("{} ({count})", tab.title());
                                Self::button(format!("sbom-tab-{i}"), label, self.tab == tab, &theme).on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                    page.tab = tab;
                                    cx.notify();
                                }))
                            }))
                            .child(div().flex_1())
                            .child(div().w(px(280.)).px_2().py_1().rounded_md().bg(theme.tile).border_1().border_color(theme.border).child(self.search.clone())),
                    )
                    .when(self.loading && self.book.repos.is_empty() && self.book.deployments.is_empty(), |d| d.child(message("Reading sbom/ from the harness…".into())))
                    .when(!(self.loading && self.book.repos.is_empty() && self.book.deployments.is_empty()), |d| match self.tab {
                        Tab::Repos => d.child(self.repos_view(&query, &theme, cx)),
                        Tab::Dependencies => d.child(self.dependencies_view(&query, &theme, cx)),
                        Tab::Deployments => d.child(self.deployments_view(&query, &theme, cx)),
                    })
                    .into_any_element()
            }
        };

        div().id("sbom").size_full().overflow_y_scroll().bg(theme.bg).text_color(theme.fg).p_6().child(body)
    }
}
