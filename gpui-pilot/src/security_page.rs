//! Security › Scans: the harness's scan targets, each with the scanners it
//! runs, a Run button and its earlier runs (`security.rs` does the work).
//!
//! - Targets and runs are read from the project's harness on GitHub, so
//!   everyone with it sees the same. Saving or removing a target asks
//!   first, then commits `.gannin/security/targets.json`.
//! - Run Scan asks first (it probes a host and commits the result), then
//!   runs each scanner in turn on this machine and commits the run. A run
//!   that couldn't be committed stays on the page, marked, until the next
//!   launch.

use crate::charts::Theme;
use crate::issues::Tooltip;
use crate::security::{self, Book, Finding, Run, ScanResult, Scanner, Severity, Status, Target};
use chrono::Utc;
use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, Focusable, FontWeight, Hsla, SharedString, Subscription, Window};
use std::collections::{HashMap, HashSet};

/// The form, open for a target or a new one.
struct Form {
    /// None for a new target.
    id: Option<String>,
    scanners: Vec<Scanner>,
}

pub struct ScansPage {
    org: Option<String>,
    /// The project's harness, `owner/name`.
    harness: Option<String>,
    me: Option<String>,
    book: Book,
    loading: bool,
    error: Option<String>,
    selected: Option<String>,
    form: Option<Form>,
    name: Entity<editor::Editor>,
    address: Entity<editor::Editor>,
    saving: bool,
    note: Option<(String, bool)>,
    /// Runs going, by target.
    live: HashMap<String, Run>,
    /// What a going run is doing before its scanners start.
    stage: HashMap<String, String>,
    /// Finished runs the harness didn't take, shown until it's read again.
    unsaved: Vec<Run>,
    /// Runs opened, by their harness path.
    expanded: HashSet<String>,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl ScansPage {
    pub fn new(org: Option<String>, harness: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = editor::Editor::single_line(window, cx);
                editor.set_placeholder_text(placeholder, window, cx);
                editor
            })
        };
        let name = editor("API", window, cx);
        let address = editor("api.example.com or https://api.example.com", window, cx);
        let notify = |_: &mut Self, _: Entity<editor::Editor>, event: &editor::EditorEvent, cx: &mut Context<Self>| {
            if matches!(event, editor::EditorEvent::BufferEdited) {
                cx.notify();
            }
        };
        let subscriptions = vec![cx.subscribe(&name, notify), cx.subscribe(&address, notify), cx.observe_window_appearance(window, |_, _, cx| cx.notify())];
        let mut page = Self {
            org,
            harness,
            me: None,
            book: Book::default(),
            loading: false,
            error: None,
            selected: None,
            form: None,
            name,
            address,
            saving: false,
            note: None,
            live: HashMap::new(),
            stage: HashMap::new(),
            unsaved: Vec::new(),
            expanded: HashSet::new(),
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
        self.selected = None;
        self.form = None;
        self.note = None;
        self.book = Book::default();
        self.reload(cx);
    }

    pub fn set_me(&mut self, me: Option<String>) {
        self.me = me;
    }

    /// Reads the harness again, off the main thread (it runs git).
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
            let loaded = cx.background_executor().spawn(async move { security::load(&org, &harness) }).await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                page.loading = false;
                match loaded {
                    Ok(book) => {
                        page.error = None;
                        page.unsaved.retain(|u| !book.runs.iter().any(|r| r.path() == u.path()));
                        page.book = book;
                        if page.selected.as_ref().is_none_or(|id| !page.book.targets.iter().any(|t| &t.id == id)) && page.form.as_ref().is_none_or(|f| f.id.is_some()) {
                            page.selected = page.book.targets.first().map(|t| t.id.clone());
                        }
                    }
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn target(&self, id: &str) -> Option<&Target> {
        self.book.targets.iter().find(|t| t.id == id)
    }

    /// A target's runs, newest first: the one going, those not saved, then
    /// the harness's.
    fn runs(&self, id: &str) -> Vec<(Run, bool)> {
        let mut runs: Vec<(Run, bool)> = self.unsaved.iter().filter(|r| r.target == id).map(|r| (r.clone(), false)).collect();
        runs.extend(self.book.runs_for(id).map(|r| (r.clone(), true)));
        runs.sort_by(|a, b| b.0.started_at.cmp(&a.0.started_at));
        if let Some(live) = self.live.get(id) {
            runs.insert(0, (live.clone(), false));
        }
        runs
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.form = None;
        self.note = None;
        cx.notify();
    }

    // MARK: Editing

    fn open_form(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let target = id.as_deref().and_then(|id| self.target(id)).cloned();
        let (name, address, scanners) = match &target {
            Some(t) => (t.name.clone(), t.address.clone(), t.scanners.clone()),
            None => (String::new(), String::new(), Scanner::ALL.to_vec()),
        };
        self.name.update(cx, |e, cx| e.set_text(name, window, cx));
        self.address.update(cx, |e, cx| e.set_text(address, window, cx));
        self.form = Some(Form { id: target.map(|t| t.id), scanners });
        self.note = None;
        let focus = if id.is_none() { &self.address } else { &self.name };
        window.focus(&focus.focus_handle(cx), cx);
        cx.notify();
    }

    fn toggle_scanner(&mut self, scanner: Scanner, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            if let Some(i) = form.scanners.iter().position(|s| *s == scanner) {
                form.scanners.remove(i);
            } else {
                form.scanners.push(scanner);
                form.scanners.sort_by_key(|s| Scanner::ALL.iter().position(|a| a == s));
            }
            cx.notify();
        }
    }

    /// The target the form describes, or what's wrong with it.
    fn typed_target(&self, cx: &Context<Self>) -> Result<Target, String> {
        let form = self.form.as_ref().ok_or("Nothing to save.")?;
        let address = self.address.read(cx).text(cx).trim().to_string();
        let host = security::host_and_port(&address).0;
        if !security::valid_host(&host) {
            return Err("Enter a host name, an IP address or a URL.".into());
        }
        if form.scanners.is_empty() {
            return Err("Pick at least one scanner.".into());
        }
        let name = self.name.read(cx).text(cx).trim().to_string();
        let name = if name.is_empty() { host.clone() } else { name };
        let id = match &form.id {
            Some(id) => id.clone(),
            None => security::new_id(&address, &self.book.targets.iter().map(|t| t.id.clone()).collect::<Vec<_>>()),
        };
        Ok(Target { id, name, address, scanners: form.scanners.clone() })
    }

    fn save(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else { return };
        let target = if remove {
            match self.form.as_ref().and_then(|f| f.id.clone()).or(self.selected.clone()).and_then(|id| self.target(&id).cloned()) {
                Some(t) => t,
                None => return,
            }
        } else {
            match self.typed_target(cx) {
                Ok(t) => t,
                Err(error) => {
                    self.note = Some((error, true));
                    cx.notify();
                    return;
                }
            }
        };
        let (title, detail, button) = if remove {
            (format!("Stop scanning {}?", target.name), format!("Commits {} to {harness} without it. Its earlier runs stay in the harness.", security::TARGETS_PATH), "Remove Target")
        } else {
            let scanners = target.scanners.iter().map(|s| s.title()).collect::<Vec<_>>().join(" and ");
            (
                "Save the target to the harness?".to_string(),
                format!("Commits {} to {harness}: {} ({}), scanned with {scanners}. Everyone with {harness} as a project can see and run it.", security::TARGETS_PATH, target.name, target.host()),
                "Commit",
            )
        };
        let answer = window.prompt(if remove { gpui::PromptLevel::Warning } else { gpui::PromptLevel::Info }, &title, Some(&detail), &[button, "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update(cx, |page, cx| {
                page.saving = true;
                page.note = None;
                cx.notify();
            });
            let committed = cx.background_executor().spawn({
                let (org, harness, target) = (org.clone(), harness.clone(), target.clone());
                async move { security::save_target(&org, &harness, &target, remove) }
            }).await;
            let _ = this.update(cx, |page, cx| {
                page.saving = false;
                match committed {
                    Ok(pull) => {
                        // Taken as saved, so the page shows it before the harness is read again.
                        page.book.targets.retain(|t| t.id != target.id);
                        if !remove {
                            page.book.targets.push(target.clone());
                            page.selected = Some(target.id.clone());
                        } else if page.selected.as_deref() == Some(target.id.as_str()) {
                            page.selected = page.book.targets.first().map(|t| t.id.clone());
                        }
                        page.form = None;
                        page.note = Some(match pull {
                            Some(pull) => (format!("{harness} takes changes through pull requests, so it's in one: {pull}"), false),
                            None => (if remove { format!("Removed {}.", target.name) } else { format!("Saved {} to {harness}.", target.name) }, false),
                        });
                        page.reload(cx);
                    }
                    Err(error) => page.note = Some((format!("Couldn't save: {error}"), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // MARK: Running

    fn run(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness.clone()) else { return };
        let Some(target) = self.target(&id).cloned() else { return };
        if self.live.contains_key(&id) || target.scanners.is_empty() {
            return;
        }
        let what: Vec<&str> = target.scanners.iter().map(|s| match s {
            Scanner::Nmap => "Nmap probes its 1000 most common TCP ports",
            Scanner::Sslyze => "SSLyze connects over TLS to check its configuration and certificate",
        }).collect();
        let detail = format!(
            "{} from this machine, in a container. Only scan hosts you own or have permission to test. The results are committed to {harness} under {}.",
            what.join(", and "),
            security::RUNS_PREFIX.trim_end_matches('/'),
        );
        let answer = window.prompt(gpui::PromptLevel::Info, &format!("Scan {}?", target.host()), Some(&detail), &["Run Scan", "Cancel"], cx);
        let me = self.me.clone();
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let mut run = Run {
                target: target.id.clone(),
                address: target.address.clone(),
                started_at: Utc::now(),
                finished_at: None,
                by: me,
                results: target.scanners.iter().map(|s| ScanResult::waiting(*s)).collect(),
            };
            let started = run.clone();
            let _ = this.update(cx, |page, cx| {
                page.live.insert(target.id.clone(), started);
                page.stage.insert(target.id.clone(), "Getting the scanner ready".into());
                page.note = None;
                cx.notify();
            });
            let prepared = cx.background_executor().spawn(async move { security::prepare(&|_| {}) }).await;
            let _ = this.update(cx, |page, cx| {
                page.stage.remove(&target.id);
                cx.notify();
            });
            if let Err(error) = prepared {
                let _ = this.update(cx, |page, cx| {
                    page.live.remove(&target.id);
                    page.note = Some((error, true));
                    cx.notify();
                });
                return;
            }
            for i in 0..run.results.len() {
                run.results[i].status = Status::Running;
                let going = run.clone();
                let _ = this.update(cx, |page, cx| {
                    page.live.insert(target.id.clone(), going);
                    cx.notify();
                });
                let (scanner, one) = (run.results[i].scanner, target.clone());
                run.results[i] = cx.background_executor().spawn(async move { security::scan(scanner, &one) }).await;
            }
            run.finished_at = Some(Utc::now());
            let finished = run.clone();
            let _ = this.update(cx, |page, cx| {
                page.live.insert(target.id.clone(), finished);
                page.stage.insert(target.id.clone(), format!("Committing to {harness}"));
                cx.notify();
            });
            let saved = cx.background_executor().spawn({
                let (org, harness, run) = (org.clone(), harness.clone(), run.clone());
                async move { security::save_run(&org, &harness, &run) }
            }).await;
            let _ = this.update(cx, |page, cx| {
                page.live.remove(&target.id);
                page.stage.remove(&target.id);
                page.expanded.insert(run.path());
                match saved {
                    Ok(pull) => {
                        page.book.runs.insert(0, run.clone());
                        page.note = pull.map(|pull| (format!("{harness} takes changes through pull requests, so the run is in one: {pull}"), false));
                        page.reload(cx);
                    }
                    Err(error) => {
                        page.note = Some((format!("The scan ran, but couldn't be committed: {error}"), true));
                        page.unsaved.push(run.clone());
                    }
                }
                cx.notify();
            });
        })
        .detach();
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

    fn field(editor: &Entity<editor::Editor>, width: f32, theme: &Theme) -> impl IntoElement {
        div().w(px(width)).px_2().py_1().rounded_md().bg(theme.tile).border_1().border_color(theme.border).child(editor.clone())
    }

    fn color(severity: Severity, theme: &Theme) -> Hsla {
        match severity {
            Severity::High => theme.critical(),
            Severity::Medium => theme.orange(),
            Severity::Low => theme.star(),
            Severity::Info => theme.neutral(),
        }
    }

    fn pill(label: impl Into<SharedString>, color: Hsla) -> gpui::Div {
        div().flex_none().px_1p5().rounded_full().text_xs().bg(color.opacity(0.15)).text_color(color).child(label.into())
    }

    fn status_pill(status: Status, theme: &Theme) -> gpui::Div {
        match status {
            Status::Queued => Self::pill("Queued", theme.secondary),
            Status::Running => Self::pill("Running", theme.blue()),
            Status::Completed => Self::pill("Completed", theme.good()),
            Status::Failed => Self::pill("Failed", theme.critical()),
        }
    }

    /// High, medium and low counts as coloured dots with numbers; a dot
    /// with no number for none.
    fn counts(run: &Run, theme: &Theme) -> gpui::Div {
        div().flex().flex_row().items_center().gap_2().children([Severity::High, Severity::Medium, Severity::Low].into_iter().map(|s| {
            let n = run.count(s);
            let color = Self::color(s, theme);
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_0p5()
                .text_xs()
                .child(div().size(px(7.)).rounded_full().map(|d| if n > 0 { d.bg(color) } else { d.border_1().border_color(theme.neutral()) }))
                .when(n > 0, |d| d.child(div().text_color(theme.fg).child(n.to_string())))
        }))
    }

    fn ago(run: &Run) -> String {
        let now = Utc::now();
        let minutes = (now - run.started_at).num_minutes();
        match minutes {
            i64::MIN..=0 => "just now".into(),
            1 => "1 minute ago".into(),
            2..=59 => format!("{minutes} minutes ago"),
            60..=1439 => {
                let hours = minutes / 60;
                format!("{hours} hour{} ago", if hours == 1 { "" } else { "s" })
            }
            _ => crate::format::relative_date(run.started_at, now),
        }
    }

    fn targets_list(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(340.))
            .flex_none()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .children(self.book.targets.iter().enumerate().map(|(i, target)| {
                let selected = self.selected.as_deref() == Some(target.id.as_str()) && self.form.as_ref().is_none_or(|f| f.id.is_some());
                let latest = self.runs(&target.id).into_iter().next().map(|(r, _)| r);
                let (pick, run_id) = (target.id.clone(), target.id.clone());
                let going = self.live.contains_key(&target.id);
                div()
                    .id(("scan-target", i))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.select(pick.clone(), cx)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(target.name.clone()))
                            .child(
                                Self::button(format!("run-{}", target.id), if going { "Running" } else { "Run" }, false, theme)
                                    .when(going, |d| d.opacity(0.5))
                                    .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        page.run(run_id.clone(), window, cx);
                                    })),
                            ),
                    )
                    .child(div().text_xs().text_color(theme.secondary).truncate().child(target.address.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(target.scanners.iter().map(|s| s.title()).collect::<Vec<_>>().join(", "))
                            .child(div().flex_1())
                            .when_some(latest, |d, run| d.child(Self::status_pill(run.status(), theme)).child(Self::ago(&run)).child(Self::counts(&run, theme))),
                    )
            }))
    }

    fn form_view(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(form) = &self.form else { return div() };
        let editing = form.id.is_some();
        let label = |text: &str| div().w(px(90.)).flex_none().pt_1().text_sm().text_color(theme.secondary).child(text.to_string());
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(if editing { "Edit Target" } else { "New Target" }))
            .child(div().flex().flex_row().child(label("Address")).child(Self::field(&self.address, 360., theme)))
            .child(div().flex().flex_row().child(label("Name")).child(Self::field(&self.name, 360., theme)))
            .child(
                div().flex().flex_row().child(label("Scanners")).child(div().flex().flex_row().gap_2().children(Scanner::ALL.into_iter().map(|scanner| {
                    let on = form.scanners.contains(&scanner);
                    Self::button(format!("scanner-{scanner:?}"), format!("{} {}", if on { "✓" } else { " " }, scanner.title()), on, theme)
                        .tooltip(move |_, cx| cx.new(|_| Tooltip(scanner.about().into())).into())
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| page.toggle_scanner(scanner, cx)))
                }))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_xs().text_color(theme.secondary).child(format!("Saved in {} as {}.", self.harness.clone().unwrap_or_default(), security::TARGETS_PATH)))
                    .when(editing, |d| d.child(Self::button("remove-target", "Remove", false, theme).text_color(theme.critical()).on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.save(true, window, cx)))))
                    .child(Self::button("cancel-target", "Cancel", false, theme).on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.form = None;
                        page.note = None;
                        cx.notify();
                    })))
                    .child(
                        Self::button("save-target", if self.saving { "Saving" } else { "Save to Harness" }, true, theme)
                            .when(self.saving, |d| d.opacity(0.5))
                            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                                if !page.saving {
                                    page.save(false, window, cx);
                                }
                            })),
                    ),
            )
    }

    fn finding_row(finding: &Finding, new: bool, theme: &Theme) -> impl IntoElement {
        let color = Self::color(finding.severity, theme);
        div()
            .flex()
            .flex_row()
            .gap_2()
            .py_1()
            .child(div().w(px(56.)).flex_none().child(Self::pill(finding.severity.title(), color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().flex().flex_row().items_center().gap_2().text_sm().child(finding.title.clone()).when(new, |d| d.child(Self::pill("New", theme.blue()))))
                    .when(!finding.detail.is_empty(), |d| d.child(div().text_xs().text_color(theme.secondary).children(finding.detail.lines().map(|l| div().child(l.to_string()))))),
            )
    }

    fn result_view(&self, run: &Run, result: &ScanResult, theme: &Theme) -> impl IntoElement {
        let took = if result.took_secs > 0. { crate::format::compact_duration(result.took_secs) } else { String::new() };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(result.scanner.title()))
                    .child(Self::status_pill(result.status, theme))
                    .child(div().text_xs().text_color(theme.secondary).child(took))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.secondary).child(result.summary.clone())),
            )
            .when_some(result.error.clone(), |d, error| d.child(div().text_xs().text_color(theme.critical()).child(error)))
            .when(result.status == Status::Completed && result.findings.is_empty(), |d| d.child(div().text_xs().text_color(theme.secondary).child("Nothing found.")))
            .children(result.findings.iter().map(|f| Self::finding_row(f, security::is_new(&self.book, run, f), theme)))
    }

    fn runs_view(&self, target: &Target, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let runs = self.runs(&target.id);
        let stage = self.stage.get(&target.id).cloned();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Runs"))
            .when(runs.is_empty(), |d| d.child(div().text_sm().text_color(theme.secondary).child("Not scanned yet.")))
            .child(
                div().flex().flex_col().rounded_lg().border_1().border_color(theme.border).overflow_hidden().when(runs.is_empty(), |d| d.invisible()).children(runs.into_iter().enumerate().map(|(i, (run, saved))| {
                    let path = run.path();
                    let going = self.live.get(&target.id).is_some_and(|l| l.started_at == run.started_at);
                    let open = going || self.expanded.contains(&path);
                    let toggle = path.clone();
                    let unsaved = !saved && !going;
                    div()
                        .flex()
                        .flex_col()
                        .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                        .child(
                            div()
                                .id(("scan-run", i))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_3()
                                .px_3()
                                .py_2()
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.row_selected))
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                    if !page.expanded.remove(&toggle) {
                                        page.expanded.insert(toggle.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(div().w(px(10.)).text_xs().text_color(theme.secondary).child(if open { "▾" } else { "▸" }))
                                .child(div().w(px(150.)).flex_none().text_sm().child(run.started_at.with_timezone(&chrono::Local).format("%-d %b %Y, %H:%M").to_string()))
                                .child(div().w(px(110.)).flex_none().text_xs().text_color(theme.secondary).child(Self::ago(&run)))
                                .child(Self::status_pill(run.status(), theme))
                                .when(unsaved, |d| d.child(Self::pill("Not committed", theme.critical())))
                                .when_some(stage.clone().filter(|_| going), |d, stage| d.child(div().text_xs().text_color(theme.secondary).child(stage)))
                                .child(div().flex_1())
                                .when_some(run.by.clone(), |d, by| d.child(div().text_xs().text_color(theme.secondary).child(by)))
                                .child(Self::counts(&run, theme)),
                        )
                        .when(open, |d| d.child(div().flex().flex_col().px_3().pb_3().pl(px(34.)).children(run.results.iter().map(|r| self.result_view(&run, r, theme)))))
                })),
            )
    }

    fn detail(&self, target: &Target, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let going = self.live.contains_key(&target.id);
        let (edit_id, run_id) = (target.id.clone(), target.id.clone());
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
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
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(target.name.clone()))
                            .child(div().text_sm().text_color(theme.secondary).child(format!("{} · {}", target.address, target.scanners.iter().map(|s| s.title()).collect::<Vec<_>>().join(", ")))),
                    )
                    .child(Self::button("edit-target", "Edit", false, theme).on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.open_form(Some(edit_id.clone()), window, cx))))
                    .child(
                        Self::button("run-target", if going { "Running" } else { "Run Scan" }, !going, theme)
                            .when(going, |d| d.opacity(0.5))
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| page.run(run_id.clone(), window, cx))),
                    ),
            )
            .when(self.form.as_ref().is_some_and(|f| f.id.as_deref() == Some(target.id.as_str())), |d| d.child(self.form_view(theme, cx)))
            .child(self.runs_view(target, theme, cx))
    }
}

impl Render for ScansPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let message = |text: String| div().text_sm().text_color(theme.secondary).child(text).into_any_element();
        let body = match (&self.org, &self.harness) {
            (None, _) => message("Open a folder to choose an org.".into()),
            (_, None) => message("Scan targets are kept in a project's harness. Add a project in Settings first.".into()),
            (Some(_), Some(harness)) => {
                let new_form = self.form.as_ref().is_some_and(|f| f.id.is_none());
                let selected = if new_form { None } else { self.selected.clone().and_then(|id| self.target(&id).cloned()) };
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
                                "Hosts the team scans with Nmap and SSLyze. Scans run in a container on this machine; targets and results are kept in {harness}, so everyone with it as a project sees the same."
                            )))
                            .child(Self::button("add-target", "Add Target", true, &theme).on_click(cx.listener(|page, _: &ClickEvent, window, cx| page.open_form(None, window, cx)))),
                    )
                    .when_some(self.note.clone(), |d, (note, error)| d.child(div().text_sm().text_color(if error { theme.critical() } else { theme.secondary }).child(note)))
                    .when_some(self.error.clone(), |d, error| d.child(div().text_sm().text_color(theme.critical()).child(error)))
                    .when(self.loading && self.book.targets.is_empty(), |d| d.child(message("Reading the harness".into())))
                    .when(!self.loading && self.book.targets.is_empty() && !new_form && self.error.is_none(), |d| d.child(message("No targets yet. Add one to scan it.".into())))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_4()
                            .when(!self.book.targets.is_empty(), |d| d.child(self.targets_list(&theme, cx)))
                            .when(new_form, |d| d.child(div().flex_1().child(self.form_view(&theme, cx))))
                            .when_some(selected, |d, target| d.child(self.detail(&target, &theme, cx))),
                    )
                    .into_any_element()
            }
        };
        div().id("scans").size_full().overflow_y_scroll().bg(theme.bg).text_color(theme.fg).p_6().child(body)
    }
}
