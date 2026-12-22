//! A piece of work in a tab of its own: Zed's terminal, running Claude Code
//! or a shell in a folder, beside the code change it's making in Zed's diff
//! view. In place of Gannin's session window and its Changes pane.
//!
//! Gannin knows a session's state from the files Claude Code's hooks write.
//! The pilot installs no hooks, so it reads the terminal instead: output
//! moving means working, a question on screen or a bell means it needs
//! you, and quiet means it's your turn.

use crate::changes::ChangesView;
use crate::charts::Theme;
use gpui::{div, prelude::*, px, App, ClickEvent, Context, Entity, FocusHandle, Focusable, SharedString, Task, WeakEntity, Window};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use terminal::{Terminal, TerminalBuilder};
use terminal_view::TerminalView;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Claude,
    Agy,
    Shell,
}

impl Kind {
    pub fn from_provider(provider: crate::agent::Provider) -> Self {
        match provider {
            crate::agent::Provider::Claude => Kind::Claude,
            crate::agent::Provider::Agy => Kind::Agy,
        }
    }

    pub fn provider(self) -> Option<crate::agent::Provider> {
        match self {
            Kind::Claude => Some(crate::agent::Provider::Claude),
            Kind::Agy => Some(crate::agent::Provider::Agy),
            Kind::Shell => None,
        }
    }

    pub fn is_agent(self) -> bool {
        self.provider().is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Working,
    /// A permission prompt or a question on screen, or the bell rang.
    NeedsYou,
    /// Quiet: Claude has finished and waits for you.
    YourTurn,
    Ended,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Working => "Working",
            State::NeedsYou => "Needs you",
            State::YourTurn => "Your turn",
            State::Ended => "Ended",
        }
    }
}

/// How far a session's pull requests have got, shown on its tab.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// A review you posted approved the PR, or every open PR of a piece of
    /// work is approved.
    Approved,
    /// Every PR of a piece of work is merged.
    Merged,
    /// A review you posted asked for changes, or one of the work's open PRs
    /// has changes requested. Wins over approved.
    ChangesRequested,
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    Both,
    Terminal,
    Changes,
}

/// Output this recent means it's still working.
const QUIET: Duration = Duration::from_millis(1500);

pub struct SessionPage {
    pub id: u32,
    pub kind: Kind,
    /// Started the way Gannin starts a session (Work on This, a review, an
    /// Ask and so on): its state comes from the hooks' files, not the screen.
    pub launch: Option<crate::launch::Launch>,
    /// A plain Claude Code session's conversation ID, which it was started
    /// with, so the window can open it again and claude resume it.
    pub claude_id: Option<String>,
    folder: PathBuf,
    terminal: Entity<Terminal>,
    view: Entity<TerminalView>,
    changes: Entity<ChangesView>,
    /// A review session's findings, shown where Changes would be.
    review: Option<Entity<crate::review_panel::ReviewPanel>>,
    /// A Work on This session's panel: the terminal with the issue, its
    /// changes, PRs and activity beside it.
    work: Option<Entity<crate::work_panel::WorkPanel>>,
    /// A planning session's workspace, shown where Changes would be.
    planning: Option<Entity<crate::planning_panel::PlanningPanel>>,
    show: Show,
    pub state: State,
    /// Where a review or a piece of work has got (approved, merged), for
    /// its tab's badge. Kept here so the tab redraws only when it changes.
    pub outcome: Option<Outcome>,
    /// A review's new commits on its PR since the review, for its tab's
    /// badge: 0 when none, or not a review.
    pub new_commits: usize,
    /// When `new_commits` last changed, for how long it's waited.
    pub new_commits_since: chrono::DateTime<chrono::Local>,
    /// A review's PR is merged: its tab's icon says so.
    pub merged: bool,
    /// When the state last changed, for "waiting since".
    pub since: chrono::DateTime<chrono::Local>,
    /// When the tab opened: a plain session's state file from before then
    /// is the last run's (its "exited" at quit), not this one's.
    opened: std::time::SystemTime,
    /// The server a plain session runs on, its folder being a path there:
    /// no Changes, as the folder isn't on this Mac.
    server: Option<crate::servers::Server>,
    /// While Move to Server runs: where it's going and the step it's on.
    /// The whole page is covered, so nothing in it can be used meanwhile.
    pub moving: Option<(String, String)>,
    /// True when SSH failed to reach the remote server for this session.
    connect_failed: bool,
    /// Local voice dictation and composer strip for Ask / ⌘T agent sessions
    /// (and collapsible dictation bar for plain shells).
    dictation: crate::dictate::Dictation,
    dictate_editor: Entity<editor::Editor>,
    dictate_open: bool,
    /// When enabled, reads a concise spoken summary of each assistant reply aloud.
    speak_replies: bool,
    last_spoken_sig: Option<String>,
    /// The team's prompt shortcuts beside the composer, matching WorkPanel.
    shortcuts: Entity<crate::shortcuts::ShortcutBar>,
    last_output: Instant,
    _subscriptions: Vec<gpui::Subscription>,
    _tick: Task<()>,
}

/// Emitted when the title or state changes, so the tab and the work panel
/// redraw (not on every frame of output).
pub struct Changed;

impl gpui::EventEmitter<Changed> for SessionPage {}
impl gpui::EventEmitter<crate::review_panel::ExplainPr> for SessionPage {}
impl gpui::EventEmitter<crate::pull_page::OpenLinked> for SessionPage {}
impl gpui::EventEmitter<crate::pull_page::OpenPull> for SessionPage {}
impl gpui::EventEmitter<crate::issues::ShowSession> for SessionPage {}
impl gpui::EventEmitter<crate::work_panel::WorkEvent> for SessionPage {}
impl gpui::EventEmitter<crate::harness::OpenDoc> for SessionPage {}

/// The command a plain agent tab runs. `agent_id` is the tab's own key:
/// for Claude, a SessionStart hook writes whichever conversation ID is
/// running to `~/.gannin/plain/<key>` and the next start resumes that one.
/// For Antigravity (`agy`), it checks `~/.gannin/plain/<key>` if captured,
/// else launches a fresh `agy` session (and records `conversationId` if
/// `~/.gannin/plain/<key>` is updated).
fn plain_agent(kind: Kind, claude_id: Option<&str>) -> String {
    if kind == Kind::Agy {
        crate::agent::ensure_plain_agy_hook();
        // The hook goes in wherever agy runs: on a server, that's the server.
        let trust = format!("{}; {}", crate::agent::plain_agy_hook_install_shell(), crate::agent::agy_trust_shell(r#""$PWD""#));
        let Some(id) = claude_id else { return format!("{trust}; exec agy") };
        let id_q = crate::launch::quote(id);
        let file = format!("\"$HOME/.gannin/plain/{id}\"");
        return format!(
            "export GANNIN_PLAIN_KEY={id_q}; \
             {trust}; \
             cur=$(cat {file} 2>/dev/null | tr -d '[:space:]'); \
             if [ -n \"$cur\" ]; then agy --resume \"$cur\"; else agy; fi; \
             mkdir -p \"$HOME/.gannin/plain\" && printf exited > \"$HOME/.gannin/plain/{id}.state\"; \
             exec \"${{SHELL:-bash}}\" -l"
        );
    }
    let Some(id) = claude_id else { return "claude".into() };
    let file = format!("\"$HOME/.gannin/plain/{id}\"");
    // Run with the hook's JSON on stdin; base64 keeps it clear of the
    // quoting in --settings and, on a server, ssh's.
    let hook = format!(
        "s=$(sed -n 's/.*\"session_id\" *: *\"\\([^\"]*\\)\".*/\\1/p' | head -n 1); [ -n \"$s\" ] && mkdir -p \"$HOME/.gannin/plain\" && printf %s \"$s\" > {file}; exit 0"
    );
    use base64::Engine;
    let command = |script: &str| {
        let encoded = base64::engine::general_purpose::STANDARD.encode(script);
        serde_json::json!({ "type": "command", "command": format!("sh -c \"$(echo {encoded} | base64 -d)\"") })
    };
    // Its state, as a launch's hooks write theirs: the screen alone can't
    // tell, as Claude Code redraws it now and then while it waits.
    let state = |value: &str| command(&format!("mkdir -p \"$HOME/.gannin/plain\" && printf {value} > \"$HOME/.gannin/plain/{id}.state\"; exit 0"));
    let settings = serde_json::json!({
        "hooks": {
            "SessionStart": [{ "hooks": [command(&hook), state("idle")] }],
            "UserPromptSubmit": [{ "hooks": [state("working")] }],
            "PreToolUse": [{ "matcher": "*", "hooks": [state("working")] }, { "matcher": "AskUserQuestion", "hooks": [state("needs-you")] }],
            "PostToolUse": [{ "matcher": "*", "hooks": [state("working")] }],
            "Notification": [{ "matcher": "permission_prompt|elicitation_dialog", "hooks": [state("needs-you")] }],
            "Stop": [{ "hooks": [state("idle")] }],
            "SessionEnd": [{ "hooks": [state("exited")] }],
        }
    })
    .to_string();
    format!(
        "cur=$(cat {file} 2>/dev/null); case \"$cur\" in ''|*[!0-9a-f-]*) cur={id};; esac; \
         if [ -n \"$(find \"$HOME/.claude/projects\" -maxdepth 2 -name \"$cur.jsonl\" 2>/dev/null | head -n 1)\" ]; then exec claude --resume \"$cur\" --settings '{settings}'; \
         elif [ -n \"$(find \"$HOME/.claude/projects\" -maxdepth 2 -name '{id}.jsonl' 2>/dev/null | head -n 1)\" ]; then exec claude --resume {id} --settings '{settings}'; \
         else exec claude --session-id {id} --settings '{settings}'; fi"
    )
}

pub fn spawn_terminal(kind: Kind, folder: PathBuf, launch: Option<&crate::launch::Launch>, server: Option<&crate::servers::Server>, claude_id: Option<&str>, window: &Window, cx: &mut App) -> Task<anyhow::Result<TerminalBuilder>> {
    use settings::Settings;
    let settings = terminal::terminal_settings::TerminalSettings::get_global(cx).clone();
    // A resumed claude is starting until its SessionStart hook says it's
    // idle: a session cut off mid-turn (the app quit) left its state saying
    // it's working, and saying idle before claude's up would offer buttons
    // its terminal can't take yet.
    if let Some(launch) = launch {
        let dir = launch.dir();
        let _ = std::fs::remove_file(dir.join(crate::servers::CONNECT_FAILED));
        if dir.join("started").exists() {
            // A plan cut off waiting on the room, or mid-turn: its panel
            // asks claude to pick up again once it's back.
            if launch.flow == crate::launch::Flow::Plan {
                let before = std::fs::read_to_string(dir.join("state")).unwrap_or_default();
                if matches!(before.trim(), "needs-you" | "working") {
                    let _ = std::fs::write(dir.join("resumed-from"), before.trim());
                }
            }
            let _ = std::fs::write(dir.join("state"), "starting");
        }
    }
    // A launch runs its start script in a login shell from home, as
    // Gannin's terminal does.
    let (folder, shell) = match launch {
        Some(launch) => (
            std::env::var_os("HOME").map(PathBuf::from).unwrap_or(folder),
            Some(util::shell::Shell::WithArguments {
                program: crate::paths::shell(),
                args: vec![
                    "-l".into(),
                    "-i".into(),
                    "-c".into(),
                    match &launch.server {
                        // On a server: copied up and run there over ssh,
                        // its files mirrored back.
                        Some(server) => {
                            crate::servers::watch(launch);
                            crate::servers::start_command(server, launch)
                        }
                        None => format!("bash {}", crate::launch::quote(&launch.dir().join("start.sh").to_string_lossy())),
                    },
                ],
                title_override: None,
            }),
        ),
        // A plain session on a server: ssh there, into its folder, with
        // claude (or the shell) from a login shell so the profile's PATH is
        // set up.
        None => match server {
            Some(server) => {
                let run = match kind {
                    Kind::Claude | Kind::Agy => format!("exec \"${{SHELL:-/bin/bash}}\" -lic {}", crate::launch::quote(&plain_agent(kind, claude_id))),
                    Kind::Shell => "exec \"${SHELL:-/bin/bash}\" -l".to_string(),
                };
                let remote = format!("cd {} && {run}", crate::launch::quote_path(&folder));
                let failed = crate::launch::quote(&format!("Couldn't reach {} to start the session. Check it from the server button in the title bar.", server.name()));
                (
                    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default(),
                    Some(util::shell::Shell::WithArguments {
                        program: crate::paths::shell(),
                        args: vec![
                            "-l".into(),
                            "-c".into(),
                            format!(
                                "{} {}; if [ \"$?\" -eq 255 ]; then printf '\\033[31mGannin: %s\\033[0m\\n' {failed}; exec \"${{SHELL:-/bin/zsh}}\" -l; fi",
                                server.ssh_command(true),
                                crate::launch::quote(&remote)
                            ),
                        ],
                        title_override: None,
                    }),
                )
            }
            None => (folder, None),
        },
    };
    let shell = if let Some(shell) = shell { shell } else { match kind {
        Kind::Shell => util::shell::Shell::System,
        // Through a login shell, so claude / agy is on the PATH the user's
        // profile sets up.
        Kind::Claude | Kind::Agy => util::shell::Shell::WithArguments {
            program: crate::paths::shell(),
            args: vec!["-l".into(), "-i".into(), "-c".into(), plain_agent(kind, claude_id)],
            title_override: None,
        },
    } };
    TerminalBuilder::new(
        Some(folder),
        terminal::TerminalMode::interactive(),
        shell,
        Default::default(),
        settings.cursor_shape,
        settings.alternate_scroll,
        settings.max_scroll_history_lines,
        settings.path_hyperlink_regexes,
        Duration::from_millis(settings.path_hyperlink_timeout_ms),
        false,
        window.window_handle().window_id().as_u64(),
        cx,
        Vec::new(),
        util::paths::PathStyle::local(),
    )
}

impl SessionPage {
    /// What the window saves to open this session again: its launch, or a
    /// plain Claude Code session as `plain:<its conversation ID>`. A plain
    /// terminal isn't saved.
    pub fn saved_key(&self) -> Option<String> {
        match (&self.launch, &self.claude_id) {
            (Some(launch), _) => Some(launch.id.clone()),
            (None, Some(id)) => Some(format!("plain:{id}")),
            _ => None,
        }
    }

    /// Where a plain session runs, to open it there again.
    pub fn location(&self) -> crate::folders::Location {
        crate::folders::Location { path: self.folder.clone(), server: self.server.clone() }
    }

    pub fn new(
        id: u32,
        kind: Kind,
        folder: PathBuf,
        launch: Option<crate::launch::Launch>,
        server: Option<crate::servers::Server>,
        builder: TerminalBuilder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session_folder = launch.as_ref().map(|l| l.folder());
        let terminal = cx.new(|cx| builder.subscribe(cx));
        // Zed's terminal view, with no Zed workspace or project around it:
        // the handles are empty, and what needs them (opening a path the
        // terminal shows in an editor tab) does nothing.
        let view = cx.new(|cx| TerminalView::new(terminal.clone(), WeakEntity::new_invalid(), None, WeakEntity::new_invalid(), window, cx));
        let start = folder.clone();
        let watched = terminal.downgrade();
        let changes = cx.new(|cx| {
            ChangesView::new(
                move |cx| watched.upgrade().and_then(|t| t.read(cx).working_directory()).or_else(|| Some(start.clone())),
                std::time::SystemTime::now(),
                session_folder,
                window,
                cx,
            )
        });
        let review = launch
            .as_ref()
            .filter(|l| l.flow == crate::launch::Flow::Review)
            .map(|l| {
                let (launch, terminal, terminal_view) = (l.clone(), terminal.clone(), gpui::AnyView::from(view.clone()));
                cx.new(|cx| crate::review_panel::ReviewPanel::new(launch, terminal, terminal_view, window, cx))
            });
        let work = launch.as_ref().filter(|l| l.flow == crate::launch::Flow::Work).map(|l| {
            let (launch, terminal, terminal_view) = (l.clone(), terminal.clone(), gpui::AnyView::from(view.clone()));
            cx.new(|cx| crate::work_panel::WorkPanel::live(launch, terminal, terminal_view, window, cx))
        });
        let planning = launch.as_ref().filter(|l| l.flow == crate::launch::Flow::Plan).map(|l| {
            let (launch, terminal) = (l.clone(), terminal.clone());
            cx.new(|cx| crate::planning_panel::PlanningPanel::new(launch, terminal, window, cx))
        });
        // Reviews and plans open on their panel; every other session on its
        // terminal, Changes a switch away.
        let show = if review.is_some() || planning.is_some() { Show::Changes } else { Show::Terminal };
        let mut subscriptions = Vec::new();
        if let Some(work) = &work {
            subscriptions.push(cx.observe(work, |this: &mut Self, work, cx| {
                let outcome = work.read(cx).outcome();
                this.set_outcome(outcome, cx);
            }));
            // Resume, Finish, Forget and Move to Server act on the tab, so the workspace hears of them.
            subscriptions.push(cx.subscribe(work, |_, _, event: &crate::work_panel::WorkEvent, cx| {
                cx.emit(match event {
                    crate::work_panel::WorkEvent::Resume => crate::work_panel::WorkEvent::Resume,
                    crate::work_panel::WorkEvent::Forget => crate::work_panel::WorkEvent::Forget,
                    crate::work_panel::WorkEvent::MoveToServer => crate::work_panel::WorkEvent::MoveToServer,
                })
            }));
            // A plan's row opens it in a drawer, which the workspace holds.
            subscriptions.push(cx.subscribe(work, |_, _, event: &crate::harness::OpenDoc, cx| cx.emit(crate::harness::OpenDoc(event.0.clone()))));
            // So does a pull request's.
            subscriptions.push(cx.subscribe(work, |_, _, event: &crate::pull_page::OpenPull, cx| cx.emit(crate::pull_page::OpenPull(event.0.clone()))));
        }
        if let Some(review) = &review {
            subscriptions.push(cx.observe(review, |this: &mut Self, review, cx| {
                let outcome = review.read(cx).outcome();
                this.set_outcome(outcome, cx);
                let merged = review.read(cx).merged();
                if this.merged != merged {
                    this.merged = merged;
                    cx.emit(Changed);
                }
                let commits = review.read(cx).new_commits();
                if this.new_commits != commits {
                    this.new_commits = commits;
                    this.new_commits_since = chrono::Local::now();
                    cx.emit(Changed);
                }
            }));
            // Explain starts a session of its own, so the workspace hears of it.
            subscriptions.push(cx.subscribe(review, |_, _, event: &crate::review_panel::ExplainPr, cx| cx.emit(crate::review_panel::ExplainPr(event.0.clone(), event.1.clone()))));
            subscriptions.push(cx.subscribe(review, |_, _, event: &crate::harness::OpenDoc, cx| cx.emit(crate::harness::OpenDoc(event.0.clone()))));
            // Its PR sidebar's Related links, for the workspace to open.
            subscriptions.push(cx.subscribe(review, |_, _, event: &crate::pull_page::OpenLinked, cx| cx.emit(event.clone())));
            subscriptions.push(cx.subscribe(review, |_, _, event: &crate::pull_page::OpenPull, cx| cx.emit(crate::pull_page::OpenPull(event.0.clone()))));
            subscriptions.push(cx.subscribe(review, |_, _, event: &crate::issues::ShowSession, cx| cx.emit(crate::issues::ShowSession(event.0))));
        }
        subscriptions.push(cx.subscribe(&terminal, |this, _, event: &terminal::Event, cx| match event {
            terminal::Event::Wakeup => {
                this.last_output = Instant::now();
                if this.launch.is_none() && this.plain_state().is_none() && this.state != State::Working && this.state != State::Ended {
                    this.set_state(State::Working, cx);
                }
            }
            terminal::Event::Bell => this.set_state(State::NeedsYou, cx),
            terminal::Event::TitleChanged | terminal::Event::BreadcrumbsChanged => cx.emit(Changed),
            terminal::Event::CloseTerminal => this.set_state(State::Ended, cx),
            _ => {}
        }));
        let merged = review.as_ref().is_some_and(|r| r.read(cx).merged());
        let outcome = match (&review, &work) {
            (Some(review), _) => review.read(cx).outcome(),
            (_, Some(work)) => work.read(cx).outcome(),
            _ => None,
        };
        // Once a second: has the output gone quiet, and is it asking?
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |this, cx| this.settle(cx)).is_err() {
                return;
            }
        });
        let placeholder = match kind.provider() {
            Some(provider) => format!("Tell {} something", provider.name()),
            None => "Speak or type a prompt to send to this session".into(),
        };
        let dictate_editor = cx.new(|cx| {
            let mut editor = editor::Editor::auto_height(1, 5, window, cx);
            editor.set_placeholder_text(&placeholder, window, cx);
            editor
        });
        let shortcuts = cx.new(|cx| {
            let mut bar = crate::shortcuts::ShortcutBar::new();
            if let Some(launch) = &launch {
                bar.set_place(&launch.org, &launch.harness_repo, cx);
            }
            bar
        });
        subscriptions.push(cx.subscribe(&shortcuts, |this: &mut Self, _, event: &crate::shortcuts::SendShortcut, cx| {
            if this.state != State::Ended {
                this.tell(&event.0, cx);
            }
        }));
        Self {
            id,
            kind,
            launch,
            claude_id: None,
            folder,
            terminal,
            view,
            changes,
            review,
            work,
            planning,
            // A review or a plan opens on its panel; the terminal is a
            // switch away, as in Gannin. Other sessions show both.
            show,
            state: State::Working,
            outcome,
            new_commits: 0,
            new_commits_since: chrono::Local::now(),
            merged,
            since: chrono::Local::now(),
            opened: std::time::SystemTime::now(),
            server,
            moving: None,
            connect_failed: false,
            dictation: crate::dictate::Dictation::new(),
            dictate_editor,
            dictate_open: false,
            speak_replies: false,
            last_spoken_sig: None,
            shortcuts,
            last_output: Instant::now(),
            _subscriptions: subscriptions,
            _tick: tick,
        }
    }

    /// Sets the org and home harness for this session's prompt shortcuts bar.
    pub fn set_shortcut_place(&mut self, org: &str, harness: &str, cx: &mut Context<Self>) {
        self.shortcuts.update(cx, |bar, cx| bar.set_place(org, harness, cx));
    }

    fn active_server(&self) -> Option<&crate::servers::Server> {
        self.launch.as_ref().and_then(|l| l.server.as_ref()).or(self.server.as_ref())
    }

    fn set_connect_failed(&mut self, failed: bool, cx: &mut Context<Self>) {
        if self.connect_failed != failed {
            self.connect_failed = failed;
            cx.emit(Changed);
            cx.notify();
        }
    }

    fn set_outcome(&mut self, outcome: Option<Outcome>, cx: &mut Context<Self>) {
        if self.outcome != outcome {
            self.outcome = outcome;
            cx.emit(Changed);
        }
    }

    fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        if self.state != state {
            let prev = self.state;
            self.state = state;
            self.since = chrono::Local::now();
            if self.speak_replies && prev == State::Working && matches!(state, State::YourTurn | State::NeedsYou) {
                self.speak_latest_reply(cx);
            }
            cx.emit(Changed);
            cx.notify();
        }
    }

    fn transcript_lookup_id(&self) -> Option<String> {
        if let Some(launch) = &self.launch {
            return Some(launch.live_transcript_id());
        }
        let key = self.claude_id.as_deref()?;
        let recorded = crate::paths::app_dir().join("plain").join(key);
        if let Ok(s) = std::fs::read_to_string(&recorded) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        Some(key.to_string())
    }

    fn read_latest_assistant_text(id: &str) -> Option<String> {
        let path = crate::agent::transcript_path(id)?;
        let entries = crate::agent::read_transcript_entries(&path)?;
        for entry in entries.iter().rev() {
            if entry.role == crate::agent::Role::Assistant {
                let text: String = entry
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        crate::agent::Block::Text(t) if !t.trim().is_empty() => Some(t.trim()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        None
    }

    fn toggle_speak_replies(&mut self, cx: &mut Context<Self>) {
        if self.speak_replies {
            self.speak_replies = false;
            crate::dictate::stop_speaking();
            cx.notify();
            return;
        }
        self.speak_replies = true;
        // Seed with the latest already-finished reply so turning voice replies
        // on only reads new turns going forward.
        let id = self.transcript_lookup_id();
        if let Some(id) = id {
            cx.spawn(async move |this, cx| {
                let sig = cx
                    .background_executor()
                    .spawn(async move { Self::read_latest_assistant_text(&id) })
                    .await;
                let _ = this.update(cx, |this, _| {
                    if this.last_spoken_sig.is_none() {
                        this.last_spoken_sig = sig;
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn speak_latest_reply(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.transcript_lookup_id() else { return };
        cx.spawn(async move |this, cx| {
            // Give the agent's transcript JSONL a brief beat to flush after Stop.
            cx.background_executor().timer(std::time::Duration::from_millis(220)).await;
            let text = cx
                .background_executor()
                .spawn(async move { Self::read_latest_assistant_text(&id) })
                .await;
            let Some(reply) = text else { return };
            let _ = this.update(cx, |this, cx| {
                if !this.speak_replies {
                    return;
                }
                if this.last_spoken_sig.as_deref() == Some(reply.as_str()) {
                    return;
                }
                this.last_spoken_sig = Some(reply.clone());
                let summary = crate::voice_convo::summarize_for_speech(&reply);
                for sentence in crate::voice_convo::split_sentences(&summary) {
                    crate::dictate::speak(&sentence);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        // A launched session's hooks say where it is, unless SSH failed to
        // reach the server before the remote agent could start.
        if let Some(launch) = &self.launch {
            // Rely only on the exit-code marker written by `servers::start_command`:
            // OpenSSH can print transient `mux_client_request_session` warnings on
            // stderr and still succeed via a direct fallback connection.
            let failed = launch.server.is_some() && launch.dir().join(crate::servers::CONNECT_FAILED).exists();
            let state = if failed {
                State::Ended
            } else {
                match launch.state().as_deref() {
                    Some("needs-you") => State::NeedsYou,
                    Some("idle") => State::YourTurn,
                    Some("exited") | Some("stopped") => State::Ended,
                    _ => State::Working,
                }
            };
            self.set_connect_failed(failed, cx);
            self.set_state(state, cx);
            return;
        }
        if self.server.is_some() && has_connect_failure(&self.terminal.read(cx).get_content()) {
            self.set_connect_failed(true, cx);
            self.set_state(State::Ended, cx);
            return;
        }
        // A plain tab started with its hooks says the same way.
        if let Some(state) = self.plain_state() {
            let state = match state.as_str() {
                "needs-you" => State::NeedsYou,
                "idle" => State::YourTurn,
                "exited" => State::Ended,
                _ => State::Working,
            };
            if self.state != State::Ended {
                self.set_state(state, cx);
            }
            return;
        }
        if self.state != State::Working || self.last_output.elapsed() < QUIET {
            return;
        }
        let asking = self.kind.is_agent() && asks_on_screen(&self.terminal.read(cx).get_content());
        self.set_state(if asking { State::NeedsYou } else { State::YourTurn }, cx);
    }

    /// The title Claude Code (or Antigravity / the shell) gives the terminal,
    /// else what it runs and where.
    pub fn title(&self, cx: &App) -> String {
        if let Some(launch) = &self.launch {
            return launch.title.clone();
        }
        let terminal = self.terminal.read(cx);
        // Claude Code starts its terminal title with a spinner while it
        // works (✳, ◐◓◑◒, braille dots): left on, it animates in the tab.
        // The tab's icon already says whether it's working.
        let title = terminal.breadcrumb_text.trim_start_matches(|c: char| !(c.is_alphanumeric() || "#([{\"'@~/.<".contains(c))).trim();
        if !title.is_empty() {
            return title.to_string();
        }
        let folder = self.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let on = self.server.as_ref().map(|s| format!(" on {}", s.name())).unwrap_or_default();
        match self.kind {
            Kind::Claude => format!("Claude Code in {folder}{on}"),
            Kind::Agy => format!("Antigravity in {folder}{on}"),
            Kind::Shell => format!("Terminal in {folder}{on}"),
        }
    }

    pub fn folder(&self, cx: &App) -> PathBuf {
        self.terminal.read(cx).working_directory().unwrap_or_else(|| self.folder.clone())
    }

    /// Whether this session is an unattended review still occupying a
    /// review-window slot (running, or waiting on auto-post / startup).
    pub fn is_active_unattended_review(&self, cx: &App) -> bool {
        let Some(launch) = &self.launch else { return false };
        if launch.flow != crate::launch::Flow::Review || launch.unattended.is_none() {
            return false;
        }
        let panel = self.review.as_ref().map(|r| r.read(cx));
        unattended_review_active(
            self.state,
            self.since,
            chrono::Local::now(),
            panel.is_some(),
            panel.is_some_and(|p| p.has_result()),
            panel.is_some_and(|p| p.unattended_done()),
            panel.is_some_and(|p| p.again_pending()),
        )
    }
}

fn unattended_review_active(
    state: State,
    since: chrono::DateTime<chrono::Local>,
    now: chrono::DateTime<chrono::Local>,
    has_panel: bool,
    has_result: bool,
    unattended_done: bool,
    again_pending: bool,
) -> bool {
    match state {
        State::Ended => false,
        State::Working | State::NeedsYou => true,
        State::YourTurn => {
            if !has_panel {
                return false;
            }
            if unattended_done && !again_pending {
                return false;
            }
            again_pending || has_result || (now - since) < chrono::Duration::seconds(20)
        }
    }
}

impl SessionPage {

    /// Types a message into claude's terminal, then Return.
    pub fn tell(&mut self, text: &str, cx: &mut Context<Self>) {
        let (terminal, text) = (self.terminal.clone(), text.to_string());
        cx.spawn(async move |_, cx| {
            terminal.update(cx, |t, _| t.paste(&text));
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            terminal.update(cx, |t, _| t.input(b"\r".to_vec()));
        })
        .detach();
    }

    /// True for Ask / ⌘T agent sessions that render their own terminal directly
    /// (without a Work, Review, or Planning panel) and get the persistent
    /// composer + shortcuts + dictation strip at the bottom.
    fn has_agent_composer(&self) -> bool {
        self.review.is_none() && self.work.is_none() && self.planning.is_none() && self.kind.is_agent()
    }

    pub fn press_dictation_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.speak_replies {
            crate::dictate::stop_speaking();
        }
        if let Some(work) = self.work.clone() {
            work.update(cx, |w, cx| w.press_dictation_key(window, cx));
            return;
        }
        if let Some(review) = self.review.clone() {
            review.update(cx, |r, cx| r.press_dictation_key(window, cx));
            return;
        }
        if let Some(planning) = self.planning.clone() {
            planning.update(cx, |p, cx| p.press_dictation_key(window, cx));
            return;
        }
        if self.has_agent_composer() && self.state == State::Ended {
            return;
        }
        let hold = crate::dictate::prefs().hold_to_talk;
        if !hold && self.dictation.is_active() {
            self.dictation.stop();
            cx.notify();
            return;
        }
        self.dictate_open = true;
        let editor = self.dictate_editor.clone();
        self.dictation.trigger(editor, hold, window, cx, |this| &mut this.dictation, Self::auto_send_dictated);
    }

    pub fn release_dictation_hold(&mut self, cx: &mut Context<Self>) {
        if let Some(work) = self.work.clone() {
            work.update(cx, |w, cx| w.release_dictation_hold(cx));
            return;
        }
        if let Some(review) = self.review.clone() {
            review.update(cx, |r, cx| r.release_dictation_hold(cx));
            return;
        }
        if let Some(planning) = self.planning.clone() {
            planning.update(cx, |p, cx| p.release_dictation_hold(cx));
            return;
        }
        if self.dictation.release_hold() {
            cx.notify();
        }
    }

    fn auto_send_dictated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_dictated(true, window, cx);
    }

    fn send_dictated(&mut self, submit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dictation.cancel();
        if self.speak_replies {
            crate::dictate::stop_speaking();
        }
        let text = self.dictate_editor.read(cx).text(cx).trim().to_string();
        if text.is_empty() {
            return;
        }
        self.dictate_editor.update(cx, |e, cx| e.set_text("", window, cx));
        self.dictation.clear_error();
        if !self.has_agent_composer() {
            self.dictate_open = false;
            window.focus(&self.view.focus_handle(cx), cx);
        }
        if submit {
            self.tell(&text, cx);
        } else {
            self.terminal.update(cx, |t, _| t.paste(&text));
        }
        cx.notify();
    }

    fn close_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dictation.cancel();
        self.dictation.clear_error();
        self.dictate_open = false;
        window.focus(&self.view.focus_handle(cx), cx);
        cx.notify();
    }

    /// A paste into a session on a server, when the clipboard holds an
    /// image or files: Zed's terminal would send Ctrl+V for the agent to
    /// read the clipboard itself, but there it reads the server's (and
    /// fails without X forwarding), and pasted files' paths are this Mac's.
    /// So they're copied up over the server's ssh connection, into
    /// `~/.gannin/pastes/`, and their paths there are typed in, which
    /// Claude Code attaches as images. False when there's nothing to do
    /// here, so the terminal pastes as usual.
    fn paste_on_server(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(server) = self.server() else { return false };
        let Some(clipboard) = cx.read_from_clipboard() else { return false };
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut files: Vec<(String, PathBuf, Option<Vec<u8>>)> = Vec::new();
        for (i, entry) in clipboard.entries().iter().enumerate() {
            match entry {
                gpui::ClipboardEntry::Image(image) if !image.bytes.is_empty() => {
                    files.push((format!("paste-{stamp}-{i}.{}", crate::issue_parts::extension(image.format)), PathBuf::new(), Some(image.bytes.clone())));
                }
                gpui::ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths().iter().filter(|p| p.is_file()) {
                        let name: String = path.file_name().map(|n| n.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect()).unwrap_or_default();
                        files.push((format!("{stamp}-{name}"), path.clone(), None));
                    }
                }
                _ => {}
            }
        }
        if files.is_empty() {
            return false;
        }
        let terminal = self.terminal.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let uploaded = cx
                .background_executor()
                .spawn(async move {
                    let mut remote = Vec::new();
                    for (name, path, bytes) in files {
                        let bytes = match bytes {
                            Some(bytes) => bytes,
                            None => std::fs::read(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?,
                        };
                        let file = format!(".gannin/pastes/{name}");
                        let command = format!("mkdir -p \"$HOME\"/.gannin/pastes && cat > \"$HOME\"/{q} && printf %s \"$HOME\"/{q}", q = crate::launch::quote(&file));
                        let out = crate::servers::command(&server, &command, Some(&bytes))?;
                        remote.push(String::from_utf8_lossy(&out).trim().to_string());
                    }
                    Ok::<_, String>(remote)
                })
                .await;
            match uploaded {
                Ok(paths) => {
                    let text: String = paths.iter().map(|p| format!(" {}", crate::launch::quote(p))).collect::<String>() + " ";
                    terminal.update(cx, |t, _| t.paste(&text));
                }
                Err(error) => {
                    let _ = cx.update_window(window_handle, |_, window, cx| {
                        let _ = window.prompt(gpui::PromptLevel::Warning, "Couldn't paste to the server", Some(&error), &["OK"], cx);
                    });
                }
            }
        })
        .detach();
        true
    }

    /// Stops the agent mid-turn, as Esc in its terminal does. Claude Code
    /// turns on the kitty keyboard protocol, so Esc goes as `CSI 27 u`.
    /// Claude Code's Stop hook doesn't run on an interrupt, so a launched
    /// session's state file is set to idle here, as that hook would; the
    /// next prompt's hook sets it working again.
    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        let bytes = match self.kind {
            Kind::Agy => b"\x1b".to_vec(),
            _ => b"\x1b[27u".to_vec(),
        };
        self.terminal.update(cx, move |t, _| t.input(bytes));
        if let Some(launch) = &self.launch {
            let _ = std::fs::write(launch.dir().join("state"), "idle");
        }
    }

    /// The end of the terminal's screen, for Marra reading a plain session.
    pub fn screen_tail(&self, lines: usize, cx: &App) -> String {
        let content = self.terminal.read(cx).get_content();
        let all: Vec<&str> = content.lines().map(str::trim_end).collect();
        let end = all.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
        all[end.saturating_sub(lines)..end].join("\n")
    }

    /// The server it runs on, by name; None on this Mac.
    /// A plain agent tab's state as its hooks wrote it, on this Mac
    /// (a server's file is there); None for a tab started before it had
    /// them, which goes by its screen.
    fn plain_state(&self) -> Option<String> {
        if !self.kind.is_agent() || self.server.is_some() {
            return None;
        }
        let id = self.claude_id.as_deref()?;
        let path = crate::paths::app_dir().join("plain").join(format!("{id}.state"));
        // Left by the run before a relaunch: read it as this one's and the
        // resumed tab would show as ended, and stay so.
        let written = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
        if written < self.opened {
            return None;
        }
        std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// The server it runs on, if any.
    pub fn server(&self) -> Option<crate::servers::Server> {
        self.server.clone().or(self.launch.as_ref().and_then(|l| l.server.clone()))
    }

    pub fn server_name(&self) -> Option<String> {
        self.server.as_ref().or(self.launch.as_ref().and_then(|l| l.server.as_ref())).map(|s| s.name())
    }

    /// A review whose result isn't posted yet: the findings kept and the verdict.
    pub fn review_ready(&self, cx: &App) -> Option<(usize, Option<String>)> {
        let review = self.review.as_ref()?.read(cx);
        let (result, posted, kept) = review.closing();
        (result && !posted).then(|| (kept, review.verdict()))
    }

    /// A Work on This session's panel.
    pub fn work(&self) -> Option<Entity<crate::work_panel::WorkPanel>> {
        self.work.clone()
    }

    /// A review session's panel.
    pub fn review(&self) -> Option<Entity<crate::review_panel::ReviewPanel>> {
        self.review.clone()
    }

    /// Called as its tab shows or hides: the diff is read only while seen.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let show_changes = visible && self.show != Show::Terminal;
        self.changes.update(cx, |changes, _| changes.set_visible(show_changes));
    }

    /// An Ask, or a plain agent tab: what the tab column files under
    /// Asks.
    fn is_ask(&self) -> bool {
        match &self.launch {
            Some(launch) => launch.flow == crate::launch::Flow::Ask,
            None => self.kind.is_agent(),
        }
    }

    fn switch(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let option = |id: &'static str, label: &'static str, value: Show, cx: &mut Context<Self>| {
            let on = self.show == value;
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .text_color(if on { theme.fg } else { theme.secondary })
                .when(on, |d| d.bg(theme.row_selected))
                .hover(|s| s.bg(theme.row_selected))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show = value;
                    this.set_visible(true, cx);
                    cx.notify();
                }))
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .gap_0p5()
            .child(option("show-terminal", "Terminal", Show::Terminal, cx))
            .child(option("show-both", "Side by Side", Show::Both, cx))
            .child(option(
                "show-changes",
                if self.review.is_some() {
                    "Review"
                } else if self.planning.is_some() {
                    "Plan"
                } else {
                    "Changes"
                },
                Show::Changes,
                cx,
            ))
    }
}

/// Claude Code's permission prompts and questions end in a numbered choice
/// with the pointer on one, as Gannin's screen check looks for.
fn asks_on_screen(screen: &str) -> bool {
    let tail: Vec<&str> = screen.lines().rev().filter(|l| !l.trim().is_empty()).take(20).collect();
    tail.iter().any(|l| l.contains("Do you want to") || l.contains("Would you like to"))
        || tail.iter().any(|l| l.trim_start().starts_with("❯ 1."))
}

/// True when the tail of a plain remote session's terminal ends with Gannin's
/// own SSH-failure line (exit 255). Never matches transient OpenSSH warnings
/// like `mux_client_request_session`, which OpenSSH can print before falling
/// back to a direct connection that succeeds.
fn has_connect_failure(screen: &str) -> bool {
    screen
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(5)
        .any(|l| l.contains("Gannin: Couldn't reach ") && l.contains("to start the session"))
}

impl Focusable for SessionPage {
    /// The terminal's, but a review's own panel for a review: its terminal
    /// is often hidden, and focus on something not drawn would leave the
    /// window's shortcuts nowhere to go.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.review {
            Some(review) => review.read(cx).focus.clone(),
            None => self.view.focus_handle(cx),
        }
    }
}

impl SessionPage {
    /// Covers the page while it moves to a server: a spinner, where it's
    /// going and the step it's on. It takes every click, so the terminal and
    /// the panel's buttons can't be used until it's done.
    fn moving_cover(title: String, step: String, theme: &Theme) -> impl IntoElement {
        use gpui::{Animation, AnimationExt, Transformation};
        div()
            .id("session-moving")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme.bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                gpui::svg()
                    .path("icons/arrow_circle.svg")
                    .size(px(28.))
                    .flex_none()
                    .text_color(theme.secondary)
                    .with_animation("session-moving-spinner", Animation::new(Duration::from_millis(1200)).repeat(), |svg, delta| svg.with_transformation(Transformation::rotate(gpui::percentage(delta)))),
            )
            .child(div().text_lg().font_weight(gpui::FontWeight::MEDIUM).child(title))
            .child(div().max_w(px(520.)).text_sm().text_color(theme.secondary).text_center().child(step))
            .child(div().text_xs().text_color(theme.tertiary).child("The session can't be used until it's moved."))
    }

    fn bar_button(id: &'static str, label: &'static str, enabled: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_none()
            .px_2()
            .py_0p5()
            .rounded_md()
            .text_sm()
            .border_1()
            .border_color(theme.border)
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
            .when(!enabled, |d| d.opacity(0.4))
            .child(label)
    }

    /// Persistent bottom strip for Ask and ⌘T agent sessions: composer, team
    /// prompt shortcuts, voice dictation, Send, and Stop — matching WorkPanel.
    fn agent_composer_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.state != State::Ended;
        let working = self.state == State::Working;
        self.shortcuts.update(cx, |bar, cx| bar.set_enabled(running, cx));
        let dictating = self.dictation.is_active();
        let dictate_err = self.dictation.error().map(str::to_string);
        let remote_hint = self.active_server().map(|s| format!("Dictating locally → sending over SSH to {}", s.name()));
        let hold = crate::dictate::prefs().hold_to_talk;
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .when_some(dictate_err, |d, err| {
                d.child(
                    div()
                        .px(px(10.))
                        .pt_1()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.orange())
                        .child(div().flex_1().min_w_0().child(err))
                        .child(
                            div()
                                .id("session-dictate-err-dismiss")
                                .cursor_pointer()
                                .text_color(theme.secondary)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.dictation.clear_error();
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
            })
            .when_some(remote_hint.filter(|_| dictating), |d, hint| {
                d.child(div().px(px(10.)).pt_1().text_xs().text_color(theme.secondary).child(hint))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .px(px(10.))
                    .py(px(7.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if dictating { theme.critical() } else { theme.border })
                            .bg(theme.bg)
                            .when(!running, |d| d.opacity(0.5))
                            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "enter" && !event.keystroke.modifiers.shift {
                                    cx.stop_propagation();
                                    this.send_dictated(true, window, cx);
                                } else if event.keystroke.key == "escape" && this.dictation.is_active() {
                                    cx.stop_propagation();
                                    this.dictation.stop();
                                    cx.notify();
                                }
                            }))
                            .child(self.dictate_editor.clone()),
                    )
                    .child(self.shortcuts.clone())
                    .child(
                        crate::dictate::speak_toggle_button(
                            "session-speak",
                            self.speak_replies,
                            self.speak_replies && crate::dictate::is_speaking(),
                            false,
                            theme,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_speak_replies(cx))),
                    )
                    .child(
                        crate::dictate::mic_button("session-dictate", dictating, self.dictation.status(), self.dictation.level(), running, false, theme)
                            .when(running && hold, |b| {
                                b.on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                                    this.press_dictation_key(window, cx);
                                }))
                            })
                            .when(running && !hold, |b| b.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.press_dictation_key(window, cx)))),
                    )
                    .child(Self::bar_button("session-send", "Send", running, theme).when(running, |b| {
                        b.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send_dictated(true, window, cx)))
                    }))
                    .child(Self::bar_button("session-stop", "Stop", working, theme).when(working, |b| {
                        b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.interrupt(cx)))
                    })),
            )
    }

    fn dictate_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let dictating = self.dictation.is_active();
        let dictate_err = self.dictation.error().map(str::to_string);
        let remote_hint = self.active_server().map(|s| format!("Dictating locally → sending over SSH to {}", s.name()));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .when_some(dictate_err, |d, err| {
                d.child(
                    div()
                        .px_3()
                        .pt_1()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.orange())
                        .child(div().flex_1().min_w_0().child(err))
                        .child(
                            div()
                                .id("session-dictate-err-dismiss")
                                .cursor_pointer()
                                .text_color(theme.secondary)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.dictation.clear_error();
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
            })
            .when_some(remote_hint.filter(|_| dictating), |d, hint| {
                d.child(div().px_3().pt_1().text_xs().text_color(theme.secondary).child(hint))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap_2()
                    .px(px(10.))
                    .py(px(7.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if dictating { theme.critical() } else { theme.border })
                            .bg(theme.bg)
                            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "enter" && !event.keystroke.modifiers.shift {
                                    cx.stop_propagation();
                                    this.send_dictated(true, window, cx);
                                } else if event.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    if this.dictation.is_active() {
                                        this.dictation.stop();
                                        cx.notify();
                                    } else {
                                        this.close_dictation(window, cx);
                                    }
                                }
                            }))
                            .child(self.dictate_editor.clone()),
                    )
                    .child({
                        let hold = crate::dictate::prefs().hold_to_talk;
                        crate::dictate::mic_button("session-dictate-bar-mic", dictating, self.dictation.status(), self.dictation.level(), true, false, theme)
                            .when(hold, |b| {
                                b.on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                                    this.press_dictation_key(window, cx);
                                }))
                            })
                            .when(!hold, |b| b.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.press_dictation_key(window, cx))))
                    })
                    .child(
                        div()
                            .id("session-dictate-paste")
                            .flex_none()
                            .h(px(26.))
                            .px_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .text_xs()
                            .text_color(theme.secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send_dictated(false, window, cx)))
                            .child("Paste"),
                    )
                    .child(
                        div()
                            .id("session-dictate-send")
                            .flex_none()
                            .h(px(26.))
                            .px_2p5()
                            .rounded_md()
                            .bg(theme.selected)
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.on_selected)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send_dictated(true, window, cx)))
                            .child("Send"),
                    )
                    .child(
                        div()
                            .id("session-dictate-close")
                            .flex_none()
                            .size(px(26.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme.secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_dictation(window, cx)))
                            .child("×"),
                    ),
            )
    }

    fn connect_failed_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let server_name = self.active_server().map(|s| s.name()).unwrap_or_else(|| "the server".into());
        div()
            .flex_none()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.critical().opacity(0.1))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(div().flex_none().size(px(8.)).rounded_full().bg(theme.critical()))
            .child(div().flex_1().min_w_0().text_xs().text_color(theme.fg).truncate().child(format!("Couldn't reach {server_name} to start this session.")))
            .child(
                div()
                    .id("session-try-again")
                    .flex_none()
                    .px_2p5()
                    .py_0p5()
                    .rounded_md()
                    .bg(theme.selected)
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.on_selected)
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(crate::work_panel::WorkEvent::Resume)))
                    .child("Try Again"),
            )
    }
}

impl Render for SessionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let title: SharedString = self.title(cx).into();
        let state = self.state;
        let tint = match state {
            State::NeedsYou => gpui::rgb(0xFF9F0A).into(),
            State::YourTurn => theme.selected,
            State::Working => gpui::green(),
            State::Ended => theme.tertiary,
        };
        let header = div()
            .h(px(34.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().size(px(8.)).rounded_full().bg(tint))
            .child(div().font_weight(gpui::FontWeight::MEDIUM).truncate().child(title))
            .child(div().text_xs().text_color(theme.secondary).child(state.label()))
            .when_some(self.launch.as_ref(), |d, launch| {
                // What kind of session it is, and any PRs it has opened.
                d.child(div().px_1p5().rounded_sm().text_xs().bg(theme.tile).text_color(theme.secondary).child(launch.flow.label()))
                    .children(launch.pull_requests().into_iter().enumerate().map(|(i, url)| {
                        let label = url.rsplit_once("/pull/").map(|(repo, n)| format!("{}#{n}", repo.rsplit('/').next().unwrap_or(""))).unwrap_or_else(|| url.clone());
                        div()
                            .id(("session-pr", i))
                            .text_xs()
                            .text_color(theme.selected)
                            .cursor_pointer()
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(label)
                    }))
            })
            .child(div().flex_1())
            .when(self.kind.is_agent() && !self.has_agent_composer(), |d| {
                d.child(
                    crate::dictate::speak_toggle_button(
                        "session-header-speak",
                        self.speak_replies,
                        self.speak_replies && crate::dictate::is_speaking(),
                        false,
                        &theme,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_speak_replies(cx))),
                )
            })
            .when(self.planning.is_none() && !self.has_agent_composer(), |d| {
                let hold = crate::dictate::prefs().hold_to_talk;
                d.child(
                    crate::dictate::mic_button(
                        "session-dictate",
                        self.dictation.is_active(),
                        self.dictation.status(),
                        self.dictation.level(),
                        true,
                        false,
                        &theme,
                    )
                    .when(hold, |b| {
                        b.on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                            this.press_dictation_key(window, cx);
                        }))
                    })
                    .when(!hold, |b| b.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.press_dictation_key(window, cx)))),
                )
            })
            .when(self.active_server().is_some() && !self.connect_failed, |d| {
                let ended = state == State::Ended;
                d.child(
                    div()
                        .id("session-reconnect")
                        .flex_none()
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .border_1()
                        .text_xs()
                        .cursor_pointer()
                        .map(|d| {
                            if ended {
                                d.bg(theme.selected).border_color(theme.selected).text_color(theme.on_selected)
                            } else {
                                d.border_color(theme.border).text_color(theme.secondary).hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                            }
                        })
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(crate::work_panel::WorkEvent::Resume)))
                        .child(if ended { "Try Again" } else { "Reconnect" }),
                )
            })
            // A review lays out its own conversation pane, so has no switch;
            // nor has an Ask, filed under Asks with the plain Claude Code
            // tabs (the tab column's kind): they're a conversation, shown
            // as their terminal.
            .when(self.review.is_none() && self.server.is_none() && !self.is_ask(), |d| d.child(self.switch(&theme, cx)));
        let terminal = div().flex_1().min_w_0().h_full().child(self.view.clone());
        let changes = div().flex_1().min_w_0().h_full().map(|d| match (&self.review, &self.planning) {
            (Some(review), _) => d.child(review.clone()),
            (_, Some(planning)) => d.child(planning.clone()),
            _ => d.child(self.changes.clone()),
        });
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            // Pastes (⌘V, Edit › Paste, or Ctrl+V as Claude Code suggests)
            // reach the terminal through here first: on a server, images
            // and files go up to it (`paste_on_server`).
            .capture_action(cx.listener(|this, _: &terminal::Paste, window, cx| {
                if this.paste_on_server(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &editor::actions::Paste, window, cx| {
                if this.paste_on_server(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let m = &event.keystroke.modifiers;
                if this.review.is_none() && this.work.is_none() && this.planning.is_none() && crate::dictate::is_trigger_key_down(event) {
                    cx.stop_propagation();
                    if !event.is_held {
                        this.press_dictation_key(window, cx);
                    }
                    return;
                }
                if event.keystroke.key == "v" && m.control && !m.platform && !m.alt && !m.shift && this.paste_on_server(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, cx| {
                if this.review.is_none() && this.work.is_none() && this.planning.is_none() && this.dictation.is_holding() && crate::dictate::is_trigger_key_up(event) {
                    cx.stop_propagation();
                    this.release_dictation_hold(cx);
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, cx| {
                if this.review.is_none() && this.work.is_none() && this.planning.is_none() && this.dictation.is_holding() && crate::dictate::is_trigger_modifier_released(&event.modifiers) {
                    this.release_dictation_hold(cx);
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                this.release_dictation_hold(cx);
            }))
            .when_some(self.moving.clone(), |d, (title, step)| d.child(Self::moving_cover(title, step, &theme)))
            // A review's own header says all this, in one row.
            .when(self.review.is_none() && self.work.is_none(), |d| d.child(header))
            .when(self.connect_failed, |d| d.child(self.connect_failed_banner(&theme, cx)))
            .child(div().flex_1().min_h_0().flex().flex_row().map(|d| match self.show {
                _ if self.review.is_some() => d.child(changes),
                _ if self.work.is_some() => d.children(self.work.clone()),
                Show::Terminal => d.child(terminal),
                Show::Changes => d.child(changes),
                Show::Both => d.child(terminal).child(div().w(px(1.)).h_full().bg(theme.border)).child(changes),
            }))
            .when(self.has_agent_composer(), |d| d.child(self.agent_composer_bar(&theme, cx)))
            .when(
                !self.has_agent_composer()
                    && self.review.is_none()
                    && self.work.is_none()
                    && self.planning.is_none()
                    && (self.dictate_open || self.dictation.is_active() || self.dictation.error().is_some()),
                |d| d.child(self.dictate_bar(&theme, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unattended_review_slot_follows_review_status() {
        let now = chrono::Local::now();
        let just_now = now - chrono::Duration::seconds(5);
        let stale = now - chrono::Duration::seconds(30);

        // Actively working or needing input always occupies a slot.
        assert!(unattended_review_active(State::Working, stale, now, true, false, false, false));
        assert!(unattended_review_active(State::Working, stale, now, true, true, true, false));
        assert!(unattended_review_active(State::NeedsYou, stale, now, true, false, false, false));

        // Ended never occupies a slot.
        assert!(!unattended_review_active(State::Ended, just_now, now, true, false, false, false));

        // Completed & auto-posted while tab stays open (State::YourTurn) frees the slot.
        assert!(!unattended_review_active(State::YourTurn, just_now, now, true, true, true, false));

        // Still posting after result arrived keeps the slot occupied.
        assert!(unattended_review_active(State::YourTurn, stale, now, true, true, false, false));

        // Briefly idle right after SessionStart/Stop holds the slot while hooks/transcript catch up,
        // then releases if no result ever arrives.
        assert!(unattended_review_active(State::YourTurn, just_now, now, true, false, false, false));
        assert!(!unattended_review_active(State::YourTurn, stale, now, true, false, false, false));

        // Review Again pressed on a finished tab holds the slot again.
        assert!(unattended_review_active(State::YourTurn, stale, now, true, true, true, true));
    }

    #[test]
    fn detects_ssh_connect_failures_from_terminal_output() {
        let actual_failure = "Starting on mini\nmux_client_request_session: session request failed: Session open refused by peer\nkex_exchange_identification: read: Connection reset by peer\nGannin: Couldn't reach mini to start the session. Check it from the server button in the title bar.\n➜  ~\n";
        assert!(has_connect_failure(actual_failure));

        // OpenSSH prints mux_client_request_session when ControlMaster is full,
        // then falls back to a direct connection and starts the agent normally.
        let recovered_mux = "Starting on mini\nmux_client_request_session: session request failed: Session open refused by peer\nWelcome to Claude Code\nRead(~/code/ctrl-hub/harness/STANDARDS.md)\nRunning command...\n";
        assert!(!has_connect_failure(recovered_mux));
        assert!(!has_connect_failure("Starting on mini\nWelcome to Claude Code\n"));
    }
}
