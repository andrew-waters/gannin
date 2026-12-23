//! A consolidated, single-window shell: the title bar with the org
//! switcher, the navigation sidebar, pages as tabs (a session, its terminal
//! and its code change, is a tab too, in place of the Claude Code window),
//! and on the right the menu bar's "Your work", which lists what's in
//! flight and switches to it.

use crate::charts::{histogram_cell, spark_bars, Theme};
use crate::data;
use crate::format::{compact_duration, duration_or_dash, percent, relative_date};
use crate::detail::{self, IssueText, Workflow};
use crate::projects::{self, Project};
use crate::issues::{pill, ColumnDrag, IssueItem, IssuesPage, IssuesSaved, OpenIssue};
use crate::auth::{self, DeviceCode, Poll, Viewer};
use crate::avatars::avatar;
use crate::markdown::markdown;
use chrono::{DateTime, Local, Utc};
use std::sync::Arc;
use crate::metrics::RepoStats;
use crate::page::{ActionsPage, OpenRepo};
use crate::session::{self, Changed, Kind, SessionPage, State};
use crate::prs::{OpenPr, OpenPrs, ResumePrs, PrItem, PrState, PrsPage, PrsSaved, ReviewPrs, ShowReview};
use crate::state::{remove_slot, CiSaved, SavedState, SavedTab};
use crate::work::{self, Work};
use gpui::{
    actions, anchored, Focusable, black, deferred, div, ease_out_quint, prelude::*, px, relative, Animation, AnimationExt, AnyElement, ClickEvent, Context, App, Entity, FocusHandle, FontWeight, KeyBinding,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString, Subscription, Window,
    WindowAppearance,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

actions!(shell, [OpenSettings, CheckForUpdates, ToggleSidebar, ToggleSync, ToggleTabsOnLeft, ToggleHarness, Refresh, NewAgentSession, NewClaudeSession, NewAgySession, UseClaudeDefault, UseAgyDefault, NewTerminal, NewAsk, NewQuickChange, NewPlan, CloseTab, NextTab, PreviousTab, OpenSwitcher, OpenFolder, NewWindow]);

pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(crate::zed::keys("ctrl-secondary-s"), ToggleSidebar, None),
        // The panels in the order the bar along the bottom shows them.
        KeyBinding::new(crate::zed::keys("secondary-,"), OpenSettings, None),
        KeyBinding::new(crate::zed::keys("secondary-1"), ToggleSidebar, None),
        KeyBinding::new(crate::zed::keys("secondary-2"), ToggleHarness, None),
        KeyBinding::new(crate::zed::keys("secondary-3"), ToggleTabsOnLeft, None),
        KeyBinding::new(crate::zed::keys("secondary-4"), ToggleSync, None),
        KeyBinding::new(crate::zed::keys("secondary-t"), NewAgentSession, None),
        KeyBinding::new("ctrl-`", NewTerminal, None),
        KeyBinding::new(crate::zed::keys("secondary-w"), CloseTab, None),
        KeyBinding::new(crate::zed::keys("secondary-shift-n"), NewWindow, None),
        KeyBinding::new(crate::zed::keys("secondary-shift-right"), NextTab, None),
        KeyBinding::new(crate::zed::keys("secondary-shift-left"), PreviousTab, None),
        KeyBinding::new(crate::zed::keys("secondary-shift-]"), NextTab, None),
        KeyBinding::new(crate::zed::keys("secondary-shift-["), PreviousTab, None),
        // ⇧⌘[ and ⇧⌘] arrive as ⌘{ and ⌘}, as Zed binds them.
        KeyBinding::new(crate::zed::keys("secondary-}"), NextTab, None),
        KeyBinding::new(crate::zed::keys("secondary-{"), PreviousTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new(crate::zed::keys("secondary-alt-o"), OpenSwitcher, None),
        KeyBinding::new(crate::zed::keys("secondary-o"), OpenFolder, None),
        KeyBinding::new(crate::zed::keys("secondary-r"), Refresh, None),
    ]
}

const TITLE_BAR: f32 = 38.0;
/// Room for the traffic lights at the left of the title bar.
const TRAFFIC_LIGHTS: f32 = 78.0;

// MARK: - Navigation

/// A sidebar row, as `WorkloadTab` and `SidebarItem` name them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum Nav {
    Dashboard,
    Inbox,
    PullRequests,
    Issues,
    Epics,
    Repositories,
    Projects,
    Views,
    Scorecards,
    PrFlow,
    IssueFlow,
    Releases,
    Investments,
    RdTime,
    Ci,
    Everyone,
    Activity,
    TimeOff,
    Standup,
    Recap,
    Prioritisation,
    Planning,
    Refine,
    Hygiene,
    Onboarding,
    HarnessWorkflows,
    AgentMetrics,
    WaitingOnYou,
    Routines,
    Queue,
    /// Security › Scans: the harness's scan targets and their runs.
    Scans,
    /// Security › SBOM: apps, direct dependencies with provenance, and k8s deployments in `sbom/`.
    Sbom,
    Settings,
    /// A session's tab, by the pilot's own number for it. Not restored at
    /// launch: its terminal ended with the last run.
    Session(u32),
    /// A pull request as a page (the drawer's Open in Page), by the
    /// pilot's own number for it. Not restored at launch.
    Pull(u32),
    /// A kind of document in the team's harness.
    Harness(crate::harness::HarnessKind),
    /// Browse and upload files in the connected harness (local or remote).
    HarnessFiles,
    /// The review panel in each state, from a made-up PR (the pilot's own).
    ReviewPreview,
    /// The scheduler: its week and month.
    SchedulePreview,
    /// The workflow editor.
    WorkflowsPreview,
    /// Agents › Blueprints: Factory Blueprints as code (`.gannin/blueprints/*.yaml`).
    Blueprints,
}

impl Nav {
    pub fn title(self) -> &'static str {
        match self {
            Nav::Dashboard => "Dashboard",
            Nav::Inbox => "Inbox",
            Nav::PullRequests => "Pull Requests",
            Nav::Issues => "Issues",
            Nav::Epics => "Epics",
            Nav::Repositories => "Repositories",
            Nav::Projects => "Projects",
            Nav::Views => "Views",
            Nav::Scorecards => "Scorecards",
            Nav::PrFlow => "PR flow",
            Nav::IssueFlow => "Issue flow",
            Nav::Releases => "Releases",
            Nav::Investments => "Investments",
            Nav::RdTime => "R&D Time",
            Nav::Ci => "CI",
            Nav::Everyone => "Everyone",
            Nav::Activity => "Activity",
            Nav::TimeOff => "Time Off",
            Nav::Standup => "Standup",
            Nav::Recap => "Recap",
            Nav::Prioritisation => "Prioritisation",
            Nav::Planning => "Planning",
            Nav::Refine => "Design and Refine",
            Nav::Hygiene => "Board Hygiene",
            Nav::Onboarding => "Onboarding",
            Nav::HarnessWorkflows => "Workflows",
            Nav::AgentMetrics => "Metrics",
            Nav::WaitingOnYou => "Waiting on You",
            Nav::Routines => "Routines",
            Nav::Queue => "Queue",
            Nav::Scans => "Scans",
            Nav::Sbom => "SBOM",
            Nav::Settings => "Settings",
            Nav::Session(_) => "Session",
            Nav::Pull(_) => "Pull Request",
            Nav::Harness(kind) => kind.title(),
            Nav::HarnessFiles => "Files",
            Nav::ReviewPreview => "Review Preview",
            Nav::SchedulePreview => "Schedule",
            Nav::WorkflowsPreview => "Workflows",
            Nav::Blueprints => "Blueprints",
        }
    }
}

enum Row {
    Item(Nav),
    /// A row with rows under it, behind a disclosure triangle.
    // Used again once Projects, Views and Everyone are ported.
    #[allow(dead_code)]
    Group(Nav, Vec<Nav>),
}

struct Section {
    id: &'static str,
    /// Untitled sections can't be collapsed.
    title: Option<&'static str>,
    rows: Vec<Row>,
}

/// The sidebar in `OrgSidebar`'s order, with only the pages the pilot has.
/// The rest are commented out where they'd go, as a list of what's left
/// to port; a section with none is left out.
fn sections() -> Vec<Section> {
    use Nav::*;
    use Row::Item;
    vec![
        // Section { id: "top", title: None, rows: vec![Item(Dashboard), Item(Inbox)] },
        Section {
            id: "work",
            title: Some("Work"),
            rows: vec![
                Item(PullRequests),
                Item(Issues),
                Item(Planning),
                // Item(Epics),
                // Item(Repositories),
                // Group(Projects, vec![]),
                // Group(Views, vec![]),
            ],
        },
        Section {
            id: "delivery",
            title: Some("Delivery"),
            rows: vec![
                Item(Scorecards),
                // Item(PrFlow),
                // Item(IssueFlow),
                Item(Releases),
                // Item(Investments),
                // Item(RdTime),
                Item(Ci),
            ],
        },
        Section {
            id: "team",
            title: Some("Team"),
            rows: vec![
                // Group(Everyone, vec![]),
                Item(Activity),
                // Item(TimeOff),
            ],
        },
        // Section {
        //     id: "rituals",
        //     title: Some("Rituals"),
        //     rows: vec![Item(Standup), Item(Recap), Item(Prioritisation), Item(Planning), Item(Refine), Item(Hygiene)],
        // },
        // The team's harness is a panel of its own (`harness_panel`).
        // Section {
        //     id: "agents",
        //     title: Some("Agents"),
        //     rows: vec![Item(AgentMetrics), Item(WaitingOnYou), Item(Routines), Item(Queue)],
        // },
        // Claude Code's agents: the workflows sessions run through.
        Section { id: "agents", title: Some("Agents"), rows: vec![Item(AgentMetrics), Item(SchedulePreview), Item(WorkflowsPreview), Item(Blueprints)] },
        Section { id: "security", title: Some("Security"), rows: vec![Item(Scans), Item(Sbom)] },
    ]
}

/// The orgs being synced now, by any window.
static SYNCING: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// The Wayland app ID / X11 WM_CLASS. Desktop environments match it to
/// `gannin-gpui-pilot.desktop` for the window's icon (`task install-desktop`).
pub const APP_ID: &str = "gannin-gpui-pilot";

/// The window every Gannin window opens with: its own title bar, with the
/// traffic lights over it.
pub fn window_options(cx: &App) -> gpui::WindowOptions {
    window_options_for(None, cx)
}

/// A window's options, where it was when `saved`'s screen is still
/// attached and the place is on it; else centred on the main screen.
/// The place is relative to its screen, as GPUI gives and takes it.
pub fn window_options_for(saved: Option<crate::state::SavedBounds>, cx: &App) -> gpui::WindowOptions {
    let mut display_id = None;
    let placed = saved.and_then(|b| {
        let bounds = gpui::Bounds::new(gpui::point(px(b.x), px(b.y)), gpui::size(px(b.width.max(480.)), px(b.height.max(320.))));
        // Its screen: the one saved, else (saved before screens were) the main one.
        let display = match &b.display {
            Some(uuid) => cx.displays().into_iter().find(|d| d.uuid().is_ok_and(|u| u.to_string() == *uuid))?,
            None => cx.primary_display()?,
        };
        // Its top-left corner (with room to grab the title bar) on that screen.
        let size = display.bounds().size;
        let (gx, gy) = (b.x + 40., b.y + 10.);
        if gx < 0. || gy < 0. || gx > f32::from(size.width) || gy > f32::from(size.height) {
            return None;
        }
        display_id = Some(display.id());
        Some(if b.maximized { gpui::WindowBounds::Maximized(bounds) } else { gpui::WindowBounds::Windowed(bounds) })
    });
    gpui::WindowOptions {
        window_bounds: Some(placed.unwrap_or_else(|| gpui::WindowBounds::Windowed(gpui::Bounds::centered(None, gpui::size(px(1440.), px(940.)), cx)))),
        display_id,
        titlebar: Some(gpui::TitlebarOptions { title: Some("Gannin".into()), appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.), px(12.))) }),
        app_id: Some(crate::shell::APP_ID.into()),
        ..Default::default()
    }
}

/// Whether a tab's session runs: pages and live sessions are active, a
/// session whose claude has ended is stopped.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum TabStatus {
    Active,
    Stopped,
}

impl TabStatus {
    fn title(self) -> &'static str {
        match self {
            TabStatus::Active => "Active",
            TabStatus::Stopped => "Stopped",
        }
    }
}

/// What Resume All tells each session Pause All stopped.
const RESUME: &str = "Carry on from where you were interrupted.";

/// Message: one message to several Claude Code sessions at once. While
/// it's open, each session's tab has a checkbox; those ticked get it.
struct Broadcast {
    field: Entity<editor::Editor>,
    picked: std::collections::HashSet<u32>,
    /// The team's shortcuts, each sent to the sessions ticked.
    shortcuts: Entity<crate::shortcuts::ShortcutBar>,
    _shortcut_sent: gpui::Subscription,
}

/// What a tab is, for its icon and the tab bar's filter; in the order
/// grouped tabs go.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum TabKind {
    Pages,
    Work,
    /// Pull requests open as pages, and their reviews: one tab per PR,
    /// as a review takes over its PR's page.
    #[serde(alias = "Reviews")]
    Prs,
    Plans,
    Asks,
}

impl TabKind {
    const ALL: [TabKind; 5] = [TabKind::Pages, TabKind::Prs, TabKind::Work, TabKind::Plans, TabKind::Asks];

    fn title(self) -> &'static str {
        match self {
            TabKind::Pages => "Pages",
            TabKind::Work => "Work",
            TabKind::Prs => "PRs",
            TabKind::Plans => "Plans",
            TabKind::Asks => "Asks",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            TabKind::Pages => "icons/file.svg",
            TabKind::Work => "icons/git_branch.svg",
            TabKind::Prs => "icons/pull_request.svg",
            TabKind::Plans => "icons/list_todo.svg",
            TabKind::Asks => "icons/chat.svg",
        }
    }
}

#[derive(Clone, Copy)]
enum Edge {
    Harness,
    Sidebar,
    Inspector,
}

/// What the inspector shows; issues open in drawers instead.
enum Inspected {
    Repo(RepoStats),
}

struct NewIssueSubpage {
    form: Entity<crate::new_issue::NewIssueForm>,
    _subscription: Subscription,
    tab: u64,
    showing: bool,
}

/// An issue or a pull request in a drawer.
struct Drawer {
    /// Unique per drawer opened, so each one slides in once.
    seq: usize,
    item: DrawerItem,
    /// Whether the non-default agent dropdown on Work on This or Start Session is open.
    work_menu_open: bool,
    /// Its description and comments: nil while they load, then what's
    /// cached, then what GitHub sent.
    text: Option<Option<Arc<IssueText>>>,
    /// A PR's Related (what it closes, what mentions it, its plans and
    /// requirements), fetched for the drawer's sidebar.
    related: Option<Entity<crate::pull_page::PullPage>>,
}

enum DrawerItem {
    Issue(IssueDrawer),
    Pull(PrItem),
    Doc(crate::harness::Doc),
}

/// An issue, with its parent and sub-issues looked up when it opened.
struct IssueDrawer {
    issue: IssueItem,
    parent: Option<IssueItem>,
    sub_issues: Vec<IssueItem>,
}

/// Wide enough for the issue and its board fields side by side, as
/// `IssueWindow` lays them out; narrower windows cap it.
const DRAWER_WIDTH: f32 = 900.0;
/// How far each drawer beneath the top one shows, as `drawerPeek`.
const DRAWER_PEEK: f32 = 14.0;

/// The workload sync's state, for the title bar.
#[derive(Default)]
struct SyncStatus {
    running: bool,
    error: Option<String>,
    /// The steps of the sync under way, or of the last one.
    progress: crate::sync::Progress,
    /// The org being synced now, or last.
    org: Option<String>,
    /// Recent syncs, newest first.
    runs: Vec<SyncRun>,
    open: bool,
    prefs: crate::state::SyncPrefs,
    /// When Your Work's live query last ran.
    work_at: Option<std::time::Instant>,
}

/// One sync, for the popover's log.
struct SyncRun {
    org: String,
    at: chrono::DateTime<chrono::Utc>,
    took: std::time::Duration,
    result: Result<crate::sync::Report, String>,
}

/// Signing in with GitHub, step by step, as `SignInView`.
enum SignIn {
    Requesting,
    Code { code: DeviceCode, copied: bool },
    Finishing,
    Failed(String),
}

/// What a tab shows: a page of its own (so two Issues tabs can be filtered
/// differently), or nothing of its own (a session's, or an unported page).
#[derive(Clone)]
enum Page {
    Issues(Entity<IssuesPage>),
    Prs(Entity<PrsPage>),
    Ci(Entity<ActionsPage>),
    Scorecard(Entity<crate::scorecard::ScorecardPage>),
    Activity(Entity<crate::activity::ActivityPage>),
    Harness(Entity<crate::harness::HarnessPage>),
    HarnessFiles(Entity<crate::harness_files::HarnessFilesPage>),
    ReviewPreview(Entity<crate::review_preview::ReviewPreview>),
    SchedulePreview(Entity<crate::schedule_page::SchedulePage>),
    WorkflowsPreview(Entity<crate::workflows_page::WorkflowsPage>),
    Blueprints(Entity<crate::blueprints_page::BlueprintsPage>),
    Planning(Entity<crate::planning_page::PlanningPage>),
    AgentMetrics(Entity<crate::agent_metrics::AgentMetricsPage>),
    Releases(Entity<crate::releases::ReleasesPage>),
    Settings(Entity<crate::settings_page::SettingsPage>),
    Scans(Entity<crate::security_page::ScansPage>),
    Sbom(Entity<crate::sbom_page::SbomPage>),
    Pull(Entity<crate::pull_page::PullPage>),
    None,
}

/// A tab: its page, and the name given it. A named tab is a view of its
/// own: the sidebar never switches to it or replaces it.
struct Tab {
    id: u64,
    nav: Nav,
    name: Option<String>,
    page: Page,
}

/// A tab being dragged: where it was, and its name for the drag image.
#[derive(Clone)]
struct DraggedTab(usize, String);

/// What a title bar switcher picks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    /// Open Recent: the folders opened, and opening another.
    Folder,
    Project,
}

/// A switcher open in the title bar, as Zed's project picker.
struct Switcher {
    pick: Pick,
    query: String,
    highlighted: usize,
    /// Typing a path on this server to open, in place of the list.
    server: Option<crate::servers::Server>,
}

/// A stack reviewed in order: the PRs, which is under review (claude's
/// session id), and the results so far, which brief the ones after.
pub struct StackRun {
    prs: Vec<crate::review_stack::StackPr>,
    provider: crate::agent::Provider,
    at: usize,
    current: Option<String>,
    done: Vec<(crate::review_stack::StackPr, crate::review::ReviewResult)>,
}

pub struct Workspace {
    focus: FocusHandle,
    switcher_focus: FocusHandle,
    agent_picker: Option<usize>,
    agent_picker_focus: FocusHandle,
    /// A tab being renamed (by its id), in Zed's single-line editor.
    renaming: Option<(u64, Entity<editor::Editor>)>,
    _rename_subscription: Option<Subscription>,
    orgs: Vec<String>,
    org: Option<String>,
    /// The org's projects, each a harness, and the one picked by its id.
    projects: Vec<Project>,
    project: Option<String>,
    /// The folder the window has open, as a Zed window has a project: its
    /// org's harnesses there are the window's projects, and its sessions
    /// run where it is (this Mac or a server).
    folder: Option<crate::folders::Opened>,
    /// The folder saved, kept while it can't be read (a server that's
    /// off), so it isn't forgotten.
    saved_folder: Option<crate::folders::Location>,
    /// A folder being read, by its place, for the title bar.
    opening: Option<String>,
    /// How the org's issues move through its board, for drawer timing.
    workflow: Workflow,
    collapsed_sections: HashSet<&'static str>,
    expanded_groups: HashSet<Nav>,
    tabs: Vec<Tab>,
    next_tab: u64,
    /// What a new tab of each page starts from.
    templates: (IssuesSaved, PrsSaved, CiSaved),
    active: usize,
    inspector: Option<Inspected>,
    sidebar_open: bool,
    /// Tabs in a column on the left, in place of the bar across the top.
    tabs_on_left: bool,
    inspector_open: bool,
    sidebar_width: f32,
    harness_width: f32,
    inspector_width: f32,
    resizing: Option<Edge>,
    switcher: Option<Switcher>,
    /// The Remotes popover, open under the title bar.
    remotes: Option<Entity<crate::remotes::Remotes>>,
    /// Servers whose check is running, by key.
    checking_servers: std::collections::HashSet<String>,
    _remotes_subscription: Option<Subscription>,
    /// Bottom first; the last is on top.
    drawers: Vec<Drawer>,
    drawer_seq: usize,
    /// Every issue, never shown: what drawers and Your Work look up.
    issues: Entity<IssuesPage>,
    sessions: Vec<Entity<SessionPage>>,
    next_session: u32,
    /// Marra, docked down the right of this window (⌘J), when it's docked.
    pub marra_dock: Option<Entity<crate::marra_view::MarraView>>,
    /// Reviews asked of you and your PRs, from the org's PR cache.
    work: Work,
    /// Who's signed in to the pilot with GitHub.
    viewer: Option<Viewer>,
    sign_in: Option<SignIn>,
    /// Polls GitHub while signing in; dropping it stops.
    sign_in_task: Option<gpui::Task<()>>,
    account_open: bool,
    /// The tab bar's "+" menu is open.
    new_menu_open: bool,
    /// The Harness panel shows, beside the navigation when that's open too.
    harness_open: bool,
    /// How many documents of each kind the org's harnesses hold.
    harness_counts: std::collections::HashMap<crate::harness::HarnessKind, usize>,
    /// New Plan, New Ask or New Quick Change, over the window.
    launch_form: Option<(Entity<crate::launch_form::LaunchForm>, Subscription)>,
    /// Review a Pull Request's picker, while it's open.
    pr_picker: Option<(Entity<crate::pr_picker::PrPicker>, Subscription)>,
    /// New Issue: a subpage over the tab it was opened on (whose page
    /// stays as it was beneath), kept when you go back from it so it
    /// resumes. The tab's ID, and whether it's showing.
    new_issue: Option<NewIssueSubpage>,
    /// The tab bar's filter by kind (None is all), whether tabs group by
    /// kind, and whether its menu is open.
    tab_filter: Option<TabKind>,
    /// Active or stopped tabs only; None is both.
    tab_status: Option<TabStatus>,
    /// The tab bar's search: a PR or issue number finds the sessions that
    /// own it (their subject, or a PR they opened); words match names.
    tab_search: Entity<editor::Editor>,
    /// Each session's PR numbers, read from its `pr` hook file at most every
    /// few seconds, by launch.
    session_prs: std::cell::RefCell<std::collections::HashMap<String, (std::time::Instant, Vec<i64>)>>,
    group_tabs: bool,
    tab_filter_open: bool,
    /// Sessions Pause All stopped, for Resume All to start again.
    paused_sessions: std::collections::HashSet<u32>,
    /// Message's composer and the sessions picked, while it's open.
    broadcast: Option<Broadcast>,
    /// Spotlight-style Voice Command Bar overlay for navigating, filtering, and
    /// launching sessions by speech or text.
    voice_hud: Option<VoiceHud>,
    /// Continuous two-way hands-free Voice Conversation mode ("Talk to Gannin").
    voice_mode: Option<VoiceMode>,
    /// Brief confirmation toast after a voice command runs: `(message, is_error, id)`.
    voice_toast: Option<(String, bool, u64)>,
    voice_toast_gen: u64,
    /// Kinds whose group of tabs is folded away.
    collapsed_kinds: std::collections::HashSet<TabKind>,
    /// Which window this is, for where its state is saved (0 is the first).
    slot: usize,
    /// Closed by the person: its state is gone and must never be written
    /// again, though its pages may still update (a fetch finishing) and
    /// call `persist` after the window's gone, which would bring it back
    /// at the next launch.
    closed: bool,
    /// Sessions being reopened at launch, which open without switching,
    /// but for the one that was showing (by its launch).
    reopening: usize,
    show_on_reopen: Option<String>,
    /// Session tabs' names, by saved key, waiting for their session to
    /// open; and the window's place as last drawn, to save.
    session_names: HashMap<String, String>,
    window_place: Option<crate::state::SavedBounds>,
    /// When each session's tab was last on screen (the active tab of the
    /// active window): a session that's finished since then wants you.
    seen: HashMap<u32, chrono::DateTime<chrono::Local>>,
    /// Folded sections (<details>) opened in a drawer's text, by key.
    open_details: HashSet<String>,
    /// The schedule's clock, once per running app: ticks every half minute
    /// across whichever workspace windows remain open, and how often it's
    /// ticked.
    schedule_ticks: u64,
    window_handle: Option<gpui::AnyWindowHandle>,
    /// Workflows for launches being started, by launch id.
    launch_workflows: std::collections::HashMap<String, crate::workflows::Workflow>,
    /// Scheduled issues being scouted now, and a scheduled start's
    /// scouting for its brief, while it's being started.
    scouting: std::collections::HashSet<String>,
    prepared: Option<String>,
    /// Add to Schedule's sheet, while it's open.
    schedule_sheet: Option<(Entity<crate::schedule_sheet::ScheduleSheet>, Subscription)>,
    /// Explain's sheet, while it's open.
    explain: Option<(Entity<crate::explain::ExplainSheet>, Subscription)>,
    /// Review Stack's confirm sheet, while it's open.
    review_stack_sheet: Option<(Entity<crate::review_stack::ReviewStackSheet>, Subscription)>,
    /// A stack being reviewed in order, and the watch on its current review.
    stack_run: Option<StackRun>,
    _stack_poll: Option<gpui::Task<()>>,
    sync: SyncStatus,
    _sync_loop: Option<gpui::Task<()>>,
    /// What was last written, so unchanged state isn't written again.
    last_saved: Option<SavedState>,
    /// Adds a todo about the drawer's issue or PR (`note_editor::linked_section`).
    linked_todo: Entity<editor::Editor>,
    /// Pinned tabs, by `tab_key`: no close button, and Close Tab passes them by.
    pinned: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

/// An issue or PR to open from a link (`Workspace::open_item`).
#[derive(Clone)]
pub struct ItemLink {
    /// GitHub's node ID, when the link has it.
    pub id: Option<String>,
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    /// Whether it's a PR; None when the link doesn't say.
    pub pull: Option<bool>,
    pub open: Option<bool>,
}

impl ItemLink {
    /// From a GitHub URL (`github.com/owner/name/issues/12`, or `pull/12`), which
    /// says the repo, number and kind; None for any other URL.
    pub fn from_url(url: &str, id: Option<String>, title: &str) -> Option<Self> {
        let path = url.split_once("github.com/")?.1;
        let mut parts = path.split(['/', '#', '?']);
        let (owner, name, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?.parse().ok()?);
        let pull = match kind {
            "pull" => true,
            "issues" => false,
            _ => return None,
        };
        Some(Self { id: id.filter(|i| !i.is_empty()), repo: format!("{owner}/{name}"), number, title: title.into(), url: url.into(), pull: Some(pull), open: None })
    }

    /// An issue linked from a PR page.
    pub fn linked(e: &crate::pull_page::OpenLinked) -> Self {
        Self { id: Some(e.id.clone()).filter(|i| !i.is_empty()), repo: e.repo.clone(), number: e.number, title: e.title.clone(), url: e.url.clone(), pull: Some(false), open: Some(e.open) }
    }

    /// A PR, maybe only a stub: the cache's copy is used when it has one.
    pub fn pull(pr: &PrItem) -> Self {
        Self { id: Some(pr.id.clone()).filter(|i| !i.is_empty()), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone(), pull: Some(true), open: None }
    }
}

/// An issue or PR's node ID, whether it's a PR, and its title, by its repo
/// and number.
fn lookup_item(token: &str, repo: &str, number: i64) -> Option<(String, bool, String)> {
    let (owner, name) = repo.split_once('/')?;
    let query = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issueOrPullRequest(number: $number) { __typename ... on Issue { id title } ... on PullRequest { id title } } } }";
    let data = crate::github::graphql(token, query, serde_json::json!({ "owner": owner, "name": name, "number": number })).ok()?;
    let node = &data["repository"]["issueOrPullRequest"];
    Some((node["id"].as_str()?.to_string(), node["__typename"] == "PullRequest", node["title"].as_str().unwrap_or_default().to_string()))
}

impl Workspace {
    fn snapshot(&self, cx: &App) -> SavedState {
        SavedState {
            org: self.org.clone(),
            project: self.project.clone(),
            folder: self.folder.as_ref().map(|f| f.location.clone()).or_else(|| self.saved_folder.clone()),
            tabs: Vec::new(),
            pinned_tabs: {
                let mut pinned: Vec<String> = self.pinned.iter().cloned().collect();
                pinned.sort();
                pinned
            },
            views: self
                .tabs
                .iter()
                .filter(|tab| !matches!(tab.nav, Nav::Session(_) | Nav::Pull(_)))
                .map(|tab| SavedTab {
                    nav: tab.nav,
                    name: tab.name.clone(),
                    issues: match &tab.page {
                        Page::Issues(page) => Some(page.read(cx).saved()),
                        _ => None,
                    },
                    prs: match &tab.page {
                        Page::Prs(page) => Some(page.read(cx).saved()),
                        _ => None,
                    },
                    ci: match &tab.page {
                        Page::Ci(page) => Some(page.read(cx).saved()),
                        _ => None,
                    },
                })
                .collect(),
            sessions: self
                .tabs
                .iter()
                .filter_map(|tab| match tab.nav {
                    Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).saved_key()),
                    _ => None,
                })
                .collect(),
            plain_sessions: self
                .tabs
                .iter()
                .filter_map(|tab| match tab.nav {
                    Nav::Session(id) => self.session(id, cx).and_then(|p| {
                        let page = p.read(cx);
                        let id = page.claude_id.clone().filter(|_| page.launch.is_none())?;
                        let provider = page.kind.provider().unwrap_or_default();
                        Some(crate::state::PlainSession { id, location: page.location(), provider })
                    }),
                    _ => None,
                })
                .collect(),
            active_session: match self.current() {
                Some(Nav::Session(id)) => self.session(id, cx).and_then(|p| p.read(cx).saved_key()),
                _ => None,
            },
            // Sessions open after the views, so the index counts the views.
            active: self.tabs.iter().take(self.active).filter(|tab| !matches!(tab.nav, Nav::Session(_) | Nav::Pull(_))).count(),
            sidebar_open: self.sidebar_open,
            tabs_on_left: self.tabs_on_left,
            harness_open: self.harness_open,
            tab_filter: self.tab_filter,
            tab_status: self.tab_status,
            group_tabs: self.group_tabs,
            collapsed_kinds: {
                let mut kinds: Vec<TabKind> = self.collapsed_kinds.iter().copied().collect();
                kinds.sort_by_key(|k| *k as u8);
                kinds
            },
            inspector_open: self.inspector_open,
            dock_open: false,
            sidebar_width: self.sidebar_width,
            inspector_width: self.inspector_width,
            dock_height: 220.0,
            collapsed_sections: {
                let mut ids: Vec<String> = self.collapsed_sections.iter().map(|id| id.to_string()).collect();
                ids.sort();
                ids
            },
            expanded_groups: {
                let mut groups: Vec<Nav> = self.expanded_groups.iter().copied().collect();
                groups.sort_by_key(|nav| format!("{nav:?}"));
                groups
            },
            tab_names: Vec::new(),
            session_names: self
                .tabs
                .iter()
                .filter_map(|tab| match (tab.nav, &tab.name) {
                    (Nav::Session(id), Some(name)) => Some((self.session(id, cx)?.read(cx).saved_key()?, name.clone())),
                    _ => None,
                })
                .collect(),
            window: self.window_place.clone(),
            sync: self.sync.prefs.clone(),
            ci: self.template_ci(cx),
            issues: self.template_issues(cx),
            prs: self.template_prs(cx),
        }
    }

    /// Writes the state when it differs from what was last written. Panel
    /// drags are left until they end, rather than written on every move.
    fn persist(&mut self, cx: &App) {
        let resizing_column = self.tabs.iter().any(|tab| match &tab.page {
            Page::Issues(page) => page.read(cx).is_resizing(),
            Page::Prs(page) => page.read(cx).is_resizing(),
            _ => false,
        });
        if self.closed || self.resizing.is_some() || resizing_column || crate::state::beside() {
            return;
        }
        let state = self.snapshot(cx);
        if self.last_saved.as_ref() != Some(&state) {
            state.save_slot(self.slot);
            self.last_saved = Some(state);
        }
    }

    pub fn new(saved: SavedState, slot: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Closing a window with sessions running asks first, as they end
        // with it; a closed window (but the first) doesn't open again.
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(entity) = this.upgrade() else { return true };
            let running = entity.read(cx).running(cx);
            let close = Self::confirm_close(running, slot, this.clone(), window, cx);
            if close {
                entity.update(cx, |workspace, _| workspace.closed = true);
            }
            close
        });
        let views = Self::saved_views(&saved);
        let sessions = saved.sessions.clone();
        let plain_sessions = saved.plain_sessions.clone();
        let active_session = saved.active_session.clone();
        let active = saved.active;
        let mut workspace = Self::build(saved, window, cx);
        workspace.slot = slot;
        workspace.window_handle = Some(window.window_handle());
        for view in &views {
            let tab = workspace.make_tab(view.nav, Some(view), window, cx);
            workspace.tabs.push(tab);
        }
        workspace.active = active.min(workspace.tabs.len().saturating_sub(1));
        workspace.load_viewer(cx);
        // The sessions that were open come back, claude resuming in each;
        // the one that was showing shows again.
        workspace.show_on_reopen = active_session;
        let launches = crate::launch::saved();
        // A test copy leaves the sessions to the copy in use.
        let sessions = if crate::state::beside() { Vec::new() } else { sessions };
        for id in &sessions {
            if let Some(plain) = id.strip_prefix("plain:").and_then(|id| plain_sessions.iter().find(|p| p.id == id)).cloned() {
                workspace.reopening += 1;
                workspace.open_session_on(Kind::from_provider(plain.provider), plain.location.path, None, plain.location.server, Some(plain.id), window, cx);
            } else if let Some(launch) = launches.iter().find(|l| &l.id == id).cloned() {
                let folder = launch.harness_path.clone();
                let kind = Kind::from_provider(launch.provider);
                workspace.reopening += 1;
                workspace.open_session(kind, folder, Some(launch), window, cx);
            }
        }
        if workspace.harness_open {
            workspace.load_harness_counts(cx);
        }
        crate::github::set_reserve(workspace.sync.prefs.reserve);
        workspace.start_sync_loop(cx);
        workspace.load_settings(cx);
        // The folder it had open; a window from before folders opens its
        // project's harness, where it's checked out here.
        let folder = workspace.saved_folder.clone().or_else(|| {
            let (org, project) = (workspace.org.clone()?, workspace.project.clone()?);
            let path = crate::launch::harness_path(&org, &project);
            path.is_dir().then(|| crate::folders::Location::here(path))
        });
        if let Some(folder) = folder {
            workspace.open_folder(folder, false, window, cx);
        }
        workspace
    }

    /// The tabs saved; from before tabs had controls of their own, each page
    /// with the one set of controls and the names given then.
    fn saved_views(saved: &SavedState) -> Vec<SavedTab> {
        if !saved.views.is_empty() {
            return saved.views.clone();
        }
        saved
            .tabs
            .iter()
            .filter(|nav| !matches!(nav, Nav::Session(_) | Nav::Pull(_)))
            .map(|&nav| SavedTab {
                nav,
                name: saved.tab_names.iter().find(|(n, _)| *n == nav).map(|(_, name)| name.clone()),
                issues: (nav == Nav::Issues).then(|| saved.issues.clone()),
                prs: (nav == Nav::PullRequests).then(|| saved.prs.clone()),
                ci: (nav == Nav::Ci).then(|| saved.ci.clone()),
            })
            .collect()
    }

    /// Reads the org's projects and workflow off the main thread, then
    /// keeps the pages to the project picked (or the first, as Gannin
    /// falls back to home).
    fn load_settings(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        self.load_work(org.clone(), cx);
        cx.spawn(async move |this, cx| {
            let loaded = org.clone();
            let settings = cx.background_executor().spawn(async move { projects::load(&loaded) }).await;
            this.update(cx, |this, cx| {
                if this.org.as_deref() != Some(org.as_str()) {
                    return;
                }
                this.projects = this.folder_projects(settings.projects);
                this.workflow = settings.workflow;
                if !this.project.as_ref().is_some_and(|id| this.projects.iter().any(|p| &p.id == id)) {
                    this.project = this.projects.first().map(|p| p.id.clone());
                }
                if let Some(harness) = this.projects.first().map(|p| p.id.clone()) {
                    for session in this.sessions.clone() {
                        if session.read(cx).launch.is_none() {
                            session.update(cx, |s, cx| s.set_shortcut_place(&org, &harness, cx));
                        }
                    }
                }
                this.apply_focus(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The picked project's repos, for the pages; none for every repo.
    fn focus_repos(&self) -> Option<Vec<String>> {
        let project = self.projects.iter().find(|p| Some(&p.id) == self.project.as_ref())?;
        (!project.repos.is_empty()).then(|| project.repos.clone())
    }

    fn apply_focus(&mut self, cx: &mut Context<Self>) {
        // The Workflows, Schedule and Harness Files pages follow the window's org and harness.
        let (org, project) = (self.org.clone(), self.project.clone());
        let harness = self.active_harness();
        let harnesses = self.known_harnesses();
        let files_target = self.active_harness_target();
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
        for page in self.pages() {
            match page {
                Page::WorkflowsPreview(page) => page.update(cx, |page, cx| page.set_project(org.clone(), project.clone(), cx)),
                Page::Blueprints(page) => page.update(cx, |page, cx| page.set_context(org.clone(), harness.clone(), server.clone(), cx)),
                Page::SchedulePreview(page) => page.update(cx, |page, cx| page.set_context(org.clone(), harness.clone(), harnesses.clone(), cx)),
                Page::HarnessFiles(page) => page.update(cx, |page, cx| page.set_target(files_target.clone(), cx)),
                Page::Scans(page) => page.update(cx, |page, cx| page.set_context(org.clone(), harness.clone(), cx)),
                Page::Sbom(page) => page.update(cx, |page, cx| page.set_context(org.clone(), harness.clone(), cx)),
                _ => {}
            }
        }
        let focus = self.focus_repos();
        for page in self.pages() {
            match page {
                Page::Issues(page) => page.update(cx, |page, cx| page.set_focus(focus.clone(), cx)),
                Page::Prs(page) => page.update(cx, |page, cx| page.set_focus(focus.clone(), cx)),
                Page::Ci(page) => page.update(cx, |page, cx| page.set_focus(focus.clone(), cx)),
                Page::Releases(page) => page.update(cx, |page, cx| page.set_focus(focus.clone(), cx)),
                _ => {}
            }
        }
        cx.notify();
    }

    fn choose_project(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        // Only one of the window's harness's projects.
        if !self.projects.iter().any(|p| p.id == id) {
            return;
        }
        self.project = Some(id);
        self.switcher = None;
        self.drawers.clear();
        self.inspector = None;
        window.focus(&self.focus, cx);
        self.apply_focus(cx);
    }

    fn build(saved: SavedState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (session_names, window_place): (HashMap<String, String>, _) = (saved.session_names.iter().cloned().collect(), saved.window.clone());
        let sync_prefs = saved.sync.clone();
        let orgs = data::orgs();
        // The saved org, while it still has a cache.
        let org = saved.org.clone().filter(|org| orgs.contains(org)).or_else(|| orgs.first().cloned());
        // Every issue, for drawers and Your Work; tabs have pages of their own.
        let issues = cx.new(|cx| IssuesPage::new(org.clone(), &IssuesSaved::default(), window, cx));
        let tab_search = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Filter", window, cx);
            editor
        });
        let pinned: HashSet<String> = saved.pinned_tabs.iter().cloned().collect();
        let linked_todo = crate::note_editor::todo_field(window, cx);
        let notes = crate::notes::NotesStore::get(cx);
        let subscriptions = vec![
            // Notes and todos show in drawers and on session tabs.
            cx.observe(&notes, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::zed::follow_appearance(window, cx);
                cx.notify();
            }),
            cx.subscribe(&tab_search, |this, _, event: &editor::EditorEvent, cx| {
                if matches!(event, editor::EditorEvent::BufferEdited) {
                    this.feed_filter(cx);
                    cx.notify();
                }
            }),
        ];
        crate::zed::follow_appearance(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            focus,
            switcher_focus: cx.focus_handle(),
            agent_picker: None,
            agent_picker_focus: cx.focus_handle(),
            renaming: None,
            _rename_subscription: None,
            orgs,
            org,
            projects: Vec::new(),
            project: saved.project.clone(),
            folder: None,
            saved_folder: saved.folder.clone(),
            opening: None,
            workflow: Workflow::default(),
            collapsed_sections: sections().iter().map(|s| s.id).filter(|id| saved.collapsed_sections.iter().any(|c| c == id)).collect(),
            expanded_groups: saved.expanded_groups.iter().copied().collect(),
            active: 0,
            tabs: Vec::new(),
            next_tab: 0,
            templates: (saved.issues.clone(), saved.prs.clone(), saved.ci.clone()),
            inspector: None,
            sidebar_open: saved.sidebar_open,
            tabs_on_left: saved.tabs_on_left,
            collapsed_kinds: saved.collapsed_kinds.iter().copied().collect(),
            tab_filter: saved.tab_filter,
            tab_status: saved.tab_status,
            tab_search,
            session_prs: Default::default(),
            group_tabs: saved.group_tabs,
            harness_open: saved.harness_open,
            inspector_open: saved.inspector_open,
            sidebar_width: saved.sidebar_width,
            harness_width: saved.sidebar_width,
            inspector_width: saved.inspector_width,
            last_saved: Some(saved),
            resizing: None,
            switcher: None,
            remotes: None,
            checking_servers: Default::default(),
            _remotes_subscription: None,
            drawers: Vec::new(),
            drawer_seq: 0,
            issues,
            sessions: Vec::new(),
            next_session: 1,
            work: Work::default(),
            viewer: None,
            sign_in: None,
            sign_in_task: None,
            account_open: false,
            new_menu_open: false,
            harness_counts: Default::default(),
            launch_form: None,
            new_issue: None,
            pr_picker: None,
            explain: None,
            review_stack_sheet: None,
            stack_run: None,
            _stack_poll: None,
            schedule_sheet: None,
            scouting: Default::default(),
            prepared: None,
            launch_workflows: Default::default(),
            schedule_ticks: 0,
            window_handle: None,
            marra_dock: None,
            reopening: 0,
            session_names,
            window_place,
            seen: HashMap::new(),
            open_details: HashSet::new(),
            slot: 0,
            closed: false,
            show_on_reopen: None,
            tab_filter_open: false,
            paused_sessions: Default::default(),
            broadcast: None,
            voice_hud: None,
            voice_mode: None,
            voice_toast: None,
            voice_toast_gen: 0,
            sync: SyncStatus { prefs: sync_prefs, ..SyncStatus::default() },
            _sync_loop: None,
            linked_todo,
            pinned,
            _subscriptions: subscriptions,
        }
    }

    /// Shows `nav`: switches to a tab of it that hasn't been named, else
    /// (or with Command held) opens a new tab beside the current one. Never
    /// replaces a tab: the page in it (a PR, a filtered list) may be one
    /// someone means to come back to. A named tab is a view someone made,
    /// and a draft is work started, so neither is switched to from here.
    fn navigate(&mut self, nav: Nav, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Drawers belong to the page under them.
        self.drawers.clear();
        let draft_tab = self.new_issue.as_ref().map(|s| s.tab);
        let reusable = |tab: &Tab| tab.name.is_none() && !matches!(tab.nav, Nav::Session(_)) && Some(tab.id) != draft_tab;
        if !new_tab {
            if let Some(index) = self.tabs.iter().position(|tab| tab.nav == nav && reusable(tab)) {
                self.activate(index, window, cx);
                return;
            }
        }
        let tab = self.make_tab(nav, None, window, cx);
        if self.tabs.is_empty() {
            self.tabs.push(tab);
            self.active = 0;
        } else {
            self.tabs.insert(self.active + 1, tab);
            self.active += 1;
        }
        self.feed_filter(cx);
        self.focus_current(window, cx);
        cx.notify();
    }

    /// The Filter box's text into every page with a search of its own
    /// (Issues, Pull Requests, the harness's kinds), narrowing each with
    /// its own search; the tabs it filters are in `tab_matches_search`.
    fn feed_filter(&mut self, cx: &mut Context<Self>) {
        let text = self.tab_search.read(cx).text(cx).trim().to_string();
        for tab in &self.tabs {
            match &tab.page {
                Page::Issues(page) => page.update(cx, |p, cx| p.set_outer(&text, cx)),
                Page::Prs(page) => page.update(cx, |p, cx| p.set_outer(&text, cx)),
                Page::Harness(page) => page.update(cx, |p, cx| p.set_outer(&text, cx)),
                _ => {}
            }
        }
    }

    /// Whether a tab's page takes the Filter box's text, so it stays while
    /// filtering.
    fn takes_filter(tab: &Tab) -> bool {
        matches!(tab.page, Page::Issues(_) | Page::Prs(_) | Page::Harness(_))
    }

    /// A tab for `nav`, with a page of its own made from `saved` (a saved
    /// tab's controls), else from the templates with nothing filtered.
    fn make_tab(&mut self, nav: Nav, saved: Option<&SavedTab>, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let org = self.org.clone();
        let page = match nav {
            Nav::Issues => {
                let state = saved.and_then(|s| s.issues.clone()).unwrap_or_else(|| self.template_issues(cx).fresh());
                let page = cx.new(|cx| IssuesPage::new(org, &state, window, cx));
                let related = self.related_sessions(cx);
                page.update(cx, |page, cx| page.set_related(related, cx));
                Page::Issues(page)
            }
            Nav::PullRequests => {
                let state = saved.and_then(|s| s.prs.clone()).unwrap_or_else(|| self.template_prs(cx).fresh());
                let page = cx.new(|cx| PrsPage::new(org, &state, window, cx));
                let me = self.viewer.as_ref().map(|v| v.login.clone());
                page.update(cx, |page, cx| page.set_me(me, cx));
                let reviewing = self.reviewing(cx);
                page.update(cx, |page, cx| page.set_reviewing(reviewing, cx));
                let related = self.related_sessions(cx);
                page.update(cx, |page, cx| page.set_related(related, cx));
                Page::Prs(page)
            }
            Nav::Ci => {
                let state = saved.and_then(|s| s.ci.clone()).unwrap_or_else(|| self.template_ci(cx));
                Page::Ci(cx.new(|cx| ActionsPage::new(org, &state, window, cx)))
            }
            Nav::Scorecards => Page::Scorecard(cx.new(|cx| crate::scorecard::ScorecardPage::new(org, cx))),
            Nav::Activity => Page::Activity(cx.new(|cx| crate::activity::ActivityPage::new(org, cx))),
            Nav::ReviewPreview => Page::ReviewPreview(cx.new(|cx| crate::review_preview::ReviewPreview::new(window, cx))),
            Nav::SchedulePreview => Page::SchedulePreview(cx.new(|cx| crate::schedule_page::SchedulePage::new(org.clone(), self.active_harness(), self.known_harnesses(), window, cx))),
            Nav::WorkflowsPreview => Page::WorkflowsPreview(cx.new(|cx| crate::workflows_page::WorkflowsPage::new(org.clone(), self.project.clone(), window, cx))),
            Nav::Blueprints => {
                let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
                Page::Blueprints(cx.new(|cx| crate::blueprints_page::BlueprintsPage::new(org.clone(), self.active_harness(), server, window, cx)))
            }
            Nav::Planning => {
                let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
                Page::Planning(cx.new(|cx| crate::planning_page::PlanningPage::new(org.clone(), server, cx)))
            }
            Nav::Harness(kind) => Page::Harness(cx.new(|cx| crate::harness::HarnessPage::new(org, kind, window, cx))),
            Nav::HarnessFiles => Page::HarnessFiles(cx.new(|cx| crate::harness_files::HarnessFilesPage::new(self.active_harness_target(), window, cx))),
            Nav::AgentMetrics => Page::AgentMetrics(cx.new(|cx| crate::agent_metrics::AgentMetricsPage::new(org.clone(), cx))),
            Nav::Releases => Page::Releases(cx.new(|cx| crate::releases::ReleasesPage::new(org.clone(), window, cx))),
            Nav::Settings => Page::Settings(cx.new(|cx| crate::settings_page::SettingsPage::new(org.clone(), window, cx))),
            Nav::Scans => {
                let page = cx.new(|cx| crate::security_page::ScansPage::new(org.clone(), self.active_harness(), window, cx));
                let me = self.viewer.as_ref().map(|v| v.login.clone());
                page.update(cx, |page, _| page.set_me(me));
                Page::Scans(page)
            }
            Nav::Sbom => Page::Sbom(cx.new(|cx| crate::sbom_page::SbomPage::new(org.clone(), self.active_harness(), window, cx))),
            _ => Page::None,
        };
        let subscriptions = Self::watch(&page, window, cx);
        self._subscriptions.extend(subscriptions);
        let focus = self.focus_repos();
        match &page {
            Page::Issues(p) => p.update(cx, |p, cx| p.set_focus(focus, cx)),
            Page::Prs(p) => p.update(cx, |p, cx| p.set_focus(focus, cx)),
            Page::Ci(p) => p.update(cx, |p, cx| p.set_focus(focus, cx)),
            Page::Releases(p) => p.update(cx, |p, cx| p.set_focus(focus, cx)),
            _ => {}
        }
        self.next_tab += 1;
        Tab { id: self.next_tab, nav, name: saved.and_then(|s| s.name.clone()), page }
    }

    /// Opens drawers, the inspector and saving from a page's events.
    fn watch(page: &Page, window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
        match page {
            Page::Issues(page) => vec![
                cx.subscribe_in(page, window, |this, _, event: &crate::issues::ShowSession, window, cx| this.show_session_tab(event.0, window, cx)),
                // A row picked in a list replaces the stack.
                cx.subscribe(page, |this, _, event: &OpenIssue, cx| {
                    this.drawers.clear();
                    this.push_drawer(event.0.clone(), cx);
                }),
                cx.subscribe_in(page, window, |this, _, event: &crate::issues::WorkOnIssues, window, cx| this.work_on_many(event.0.clone(), event.1, window, cx)),
                cx.subscribe_in(page, window, |this, _, _: &crate::issues::NewIssue, window, cx| this.open_new_issue(None, window, cx)),
                cx.subscribe_in(page, window, |this, _, event: &crate::issues::ScheduleIssues, window, cx| this.schedule_issues(event.0.clone(), window, cx)),
                // Also redraws the tab, which shows the page's count.
                cx.observe(page, |this, _, cx| {
                    this.persist(cx);
                    cx.notify();
                }),
            ],
            Page::Prs(page) => vec![
                cx.subscribe_in(page, window, |this, _, event: &crate::issues::ShowSession, window, cx| this.show_session_tab(event.0, window, cx)),
                cx.subscribe(page, |this, _, event: &OpenPr, cx| {
                    this.drawers.clear();
                    this.push_pr_drawer(event.0.clone(), cx);
                }),
                cx.subscribe_in(page, window, |this, _, event: &ReviewPrs, window, cx| this.review_many(event.0.clone(), event.1, window, cx)),
                // Each in its page (its review's tab when it has one), in the
                // order picked; the last one shows.
                cx.subscribe_in(page, window, |this, _, event: &OpenPrs, window, cx| {
                    for pr in event.0.clone() {
                        this.open_pull_page(pr, window, cx);
                    }
                }),
                // Each PR's work session, once each (two PRs from one session
                // open it once), open tabs shown, the rest reopened.
                cx.subscribe_in(page, window, |this, _, event: &ResumePrs, window, cx| {
                    let mut seen = HashSet::new();
                    for pr in &event.0 {
                        if let Some(launch) = this.work_session_for_pr(pr, cx).filter(|l| seen.insert(l.id.clone())) {
                            this.resume_launch(launch, window, cx);
                        }
                    }
                }),
                cx.subscribe_in(page, window, |this, _, event: &ShowReview, window, cx| {
                    this.show_session(&event.0.id, crate::launch::Flow::Review, window, cx);
                }),
                cx.observe(page, |this, _, cx| {
                    this.persist(cx);
                    cx.notify();
                }),
            ],
            Page::Ci(page) => vec![
                cx.subscribe(page, |this, _, event: &OpenRepo, cx| {
                    this.inspector = Some(Inspected::Repo(event.0.clone()));
                    this.inspector_open = true;
                    cx.notify();
                }),
                cx.observe(page, |this, _, cx| this.persist(cx)),
            ],
            // An issue or PR opens in its drawer, from its URL.
            Page::Activity(page) => vec![cx.subscribe(page, |this, _, event: &crate::activity::OpenItem, cx| match ItemLink::from_url(&event.url, event.issue_id.clone(), "") {
                Some(link) => {
                    this.drawers.clear();
                    this.open_item(link, cx);
                }
                None => cx.open_url(&event.url),
            })],
            // A project added, removed, made home or saved: read them again.
            Page::Settings(page) => vec![cx.subscribe(page, |this, _, _: &crate::settings_page::ProjectsChanged, cx| this.load_settings(cx))],
            Page::Releases(page) => vec![cx.subscribe(page, |this, _, event: &crate::activity::OpenItem, cx| match ItemLink::from_url(&event.url, event.issue_id.clone(), "") {
                Some(link) => {
                    this.drawers.clear();
                    this.open_item(link, cx);
                }
                None => cx.open_url(&event.url),
            })],
            Page::SchedulePreview(page) => vec![cx.subscribe_in(page, window, |this, _, event: &crate::schedule_page::RunNow, window, cx| this.run_now(&event.0, window, cx))],
            Page::Planning(page) => vec![cx.subscribe_in(page, window, |this, _, event: &crate::planning_page::PlanningAction, window, cx| match event {
                crate::planning_page::PlanningAction::Open(launch) => this.resume_launch(launch.clone(), window, cx),
                crate::planning_page::PlanningAction::New => this.open_form(crate::launch::Flow::Plan, None, window, cx),
            })],
            Page::Harness(page) => vec![cx.subscribe(page, |this, _, event: &crate::harness::OpenDoc, cx| {
                this.drawers.clear();
                let id = event.0.path.clone();
                this.open_drawer(DrawerItem::Doc(event.0.clone()), id, cx);
            })],
            Page::Blueprints(page) => vec![cx.subscribe_in(page, window, |this, _, event: &crate::blueprints_page::BlueprintEvent, window, cx| match event {
                crate::blueprints_page::BlueprintEvent::StartSession { run_id, title, brief, prompt, harness_repo, server } => {
                    this.start_blueprint_session(run_id, title, brief, prompt, harness_repo.as_deref(), server.clone(), window, cx);
                }
                crate::blueprints_page::BlueprintEvent::SendToSession { launch_id, text } => {
                    this.send_to_blueprint_session(launch_id, text, cx);
                }
                crate::blueprints_page::BlueprintEvent::OpenSession { launch_id } => {
                    this.open_blueprint_session(launch_id, window, cx);
                }
            })],
            Page::Pull(page) => vec![
                cx.subscribe_in(page, window, |this, _, event: &crate::pull_page::PullAction, window, cx| match event {
                    crate::pull_page::PullAction::Review(pr, provider) => {
                        this.review_subject_as(crate::launch::Subject { id: pr.id.clone(), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone() }, Some(*provider), None, None, window, cx);
                    }
                    crate::pull_page::PullAction::ReviewStack(pr, provider) => this.review_stack(pr.clone(), *provider, window, cx),
                    crate::pull_page::PullAction::Resume(pr) => {
                        if let Some(launch) = this.work_session_for_pr(pr, cx) {
                            this.resume_launch(launch, window, cx);
                        }
                    }
                    crate::pull_page::PullAction::Explain(pr) => this.explain_pr(pr.clone(), window, cx),
                }),
                cx.subscribe(page, |this, _, event: &crate::pull_page::OpenLinked, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::linked(event), cx);
                }),
                // A related PR opens in its drawer; Open in Page is there.
                cx.subscribe(page, |this, _, event: &crate::pull_page::OpenPull, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::pull(&event.0), cx);
                }),
                cx.subscribe_in(page, window, |this, _, event: &crate::issues::ShowSession, window, cx| this.show_session_tab(event.0, window, cx)),
                cx.subscribe(page, |this, _, event: &crate::harness::OpenDoc, cx| {
                    this.drawers.clear();
                    let id = event.0.path.clone();
                    this.open_drawer(DrawerItem::Doc(event.0.clone()), id, cx);
                }),
            ],
            // The merged PR and review sketch: Related opens as the PR page's does.
            Page::ReviewPreview(page) => vec![
                cx.subscribe(page, |this, _, event: &crate::pull_page::OpenLinked, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::linked(event), cx);
                }),
                cx.subscribe(page, |this, _, event: &crate::pull_page::OpenPull, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::pull(&event.0), cx);
                }),
                cx.subscribe(page, |this, _, event: &crate::harness::OpenDoc, cx| {
                    this.drawers.clear();
                    let id = event.0.path.clone();
                    this.open_drawer(DrawerItem::Doc(event.0.clone()), id, cx);
                }),
            ],
            _ => Vec::new(),
        }
    }

    /// Every tab's page.
    fn pages(&self) -> Vec<Page> {
        self.tabs.iter().map(|tab| tab.page.clone()).collect()
    }

    fn current_page(&self) -> Page {
        self.tabs.get(self.active).map_or(Page::None, |tab| tab.page.clone())
    }

    /// The controls a new tab starts from: the current tab's of that page,
    /// else the first such tab's, else what was saved.
    fn template_issues(&self, cx: &App) -> IssuesSaved {
        let current = self.current_page();
        let pages = std::iter::once(&current).chain(self.tabs.iter().map(|t| &t.page));
        pages.into_iter().find_map(|p| if let Page::Issues(p) = p { Some(p.read(cx).saved()) } else { None }).unwrap_or_else(|| self.templates.0.clone())
    }

    fn template_prs(&self, cx: &App) -> PrsSaved {
        let current = self.current_page();
        let pages = std::iter::once(&current).chain(self.tabs.iter().map(|t| &t.page));
        pages.into_iter().find_map(|p| if let Page::Prs(p) = p { Some(p.read(cx).saved()) } else { None }).unwrap_or_else(|| self.templates.1.clone())
    }

    fn template_ci(&self, cx: &App) -> CiSaved {
        let current = self.current_page();
        let pages = std::iter::once(&current).chain(self.tabs.iter().map(|t| &t.page));
        pages.into_iter().find_map(|p| if let Page::Ci(p) = p { Some(p.read(cx).saved()) } else { None }).unwrap_or_else(|| self.templates.2.clone())
    }

    /// The window's sessions, for Marra.
    pub fn session_pages(&self) -> &[Entity<SessionPage>] {
        &self.sessions
    }

    /// Your Work as the window has it, for Marra.
    pub fn work_lists(&self) -> &Work {
        &self.work
    }

    /// Shows a session's tab, for Marra's Open.
    pub fn reveal_session(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
            self.drawers.clear();
            self.activate(index, window, cx);
        }
    }

    fn session(&self, id: u32, cx: &App) -> Option<&Entity<SessionPage>> {
        self.sessions.iter().find(|s| s.read(cx).id == id)
    }

    /// Switches to a tab, giving a session's terminal the keyboard.
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != index {
            self.drawers.clear();
        }
        self.active = index.min(self.tabs.len().saturating_sub(1));
        // A tab the filters hide (a new one, say) shows all again.
        if let (Some(kind), Some(tab)) = (self.tab_filter, self.tabs.get(self.active)) {
            if self.tab_kind(tab, cx) != kind {
                self.tab_filter = None;
            }
        }
        if let (Some(status), Some(tab)) = (self.tab_status, self.tabs.get(self.active)) {
            if self.tab_status_of(tab, cx) != status {
                self.tab_status = None;
            }
        }
        if !self.tab_query(cx).is_empty() && self.tabs.get(self.active).is_some_and(|t| !self.tab_matches_search(t, cx)) {
            self.tab_search.update(cx, |e, cx| e.set_text("", window, cx));
        }
        self.feed_filter(cx);
        self.focus_current(window, cx);
        cx.notify();
    }

    fn focus_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current() {
            Some(Nav::Session(id)) => {
                if let Some(page) = self.session(id, cx) {
                    let handle = page.focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
            _ => window.focus(&self.focus, cx),
        }
    }

    fn open_agent_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_menu_open = false;
        self.account_open = false;
        self.switcher = None;
        let default = crate::agent::default_provider();
        let idx = crate::agent::Provider::ALL.iter().position(|&p| p == default).unwrap_or(0);
        self.agent_picker = Some(idx);
        window.focus(&self.agent_picker_focus, cx);
        cx.notify();
    }

    fn close_agent_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.agent_picker = None;
        self.focus_current(window, cx);
        cx.notify();
    }

    fn pick_agent(&mut self, provider: crate::agent::Provider, window: &mut Window, cx: &mut Context<Self>) {
        self.agent_picker = None;
        self.new_session(Kind::from_provider(provider), window, cx);
        cx.notify();
    }

    fn agent_picker_sheet(&self, selected: usize, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = crate::agent::Provider::ALL;
        let default = crate::agent::default_provider();
        let place = self.folder.as_ref().map(|f| f.location.name()).unwrap_or_else(|| "Pick folder after choosing".into());
        div()
            .id("agent-picker")
            .track_focus(&self.agent_picker_focus)
            .w(px(340.))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded_xl()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let count = crate::agent::Provider::ALL.len();
                match event.keystroke.key.as_str() {
                    "escape" => {
                        this.close_agent_picker(window, cx);
                        cx.stop_propagation();
                    }
                    "up" | "left" => {
                        if let Some(i) = this.agent_picker.as_mut() {
                            *i = if *i == 0 { count - 1 } else { *i - 1 };
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "down" | "right" | "tab" => {
                        if let Some(i) = this.agent_picker.as_mut() {
                            *i = (*i + 1) % count;
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "enter" | "space" => {
                        if let Some(i) = this.agent_picker {
                            if let Some(&provider) = crate::agent::Provider::ALL.get(i) {
                                this.pick_agent(provider, window, cx);
                            }
                        }
                        cx.stop_propagation();
                    }
                    "1" | "c" => {
                        this.pick_agent(crate::agent::Provider::Claude, window, cx);
                        cx.stop_propagation();
                    }
                    "2" | "a" => {
                        this.pick_agent(crate::agent::Provider::Agy, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Open New Tab"))
                    .child(div().text_xs().text_color(theme.secondary).child(place)),
            )
            .child(div().flex().flex_col().gap_1p5().children(providers.into_iter().enumerate().map(|(i, provider)| {
                let active = i == selected;
                let is_default = provider == default;
                div()
                    .id(SharedString::from(format!("agent-pick-{}", provider.key())))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if active { theme.selected } else { theme.border })
                    .when(active, |d| d.bg(theme.selected.opacity(0.14)))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.pick_agent(provider, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(16.)).text_xs().text_color(theme.tertiary).child(format!("{}", i + 1)))
                            .child(div().font_weight(FontWeight::MEDIUM).text_color(if active { theme.selected } else { theme.fg }).child(provider.label()))
                            .when(is_default, |d| d.child(div().text_xs().text_color(theme.secondary).child("Default"))),
                    )
                    .when(active, |d| d.child(div().text_xs().text_color(theme.secondary).child("⏎")))
            })))
            .child(div().text_xs().text_color(theme.tertiary).child("↑/↓ choose · ⏎ open · Esc cancel"))
    }

    /// Opens the session in a tab of its own, in the window's folder: on
    /// this Mac, or over ssh in that folder on the window's server. Only a
    /// window with no folder asks where to start.
    fn new_session(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(location) = self.folder.as_ref().map(|f| f.location.clone()) {
            self.open_session_on(kind, location.path, None, location.server, None, window, cx);
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(match kind {
                Kind::Claude => "Start Claude Code Here".into(),
                Kind::Agy => "Start Antigravity Here".into(),
                Kind::Shell => "Open Terminal Here".into(),
            }),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.open_session(kind, folder, None, window, cx)).ok();
        })
        .detach();
    }

    /// Move to Server: asks first, naming the server (the window's folder's,
    /// else the only one set up), then moves the session there off the main
    /// thread and resumes it there in its tab's place.
    fn move_to_server(&mut self, session: u32, launch: crate::launch::Launch, window: &mut Window, cx: &mut Context<Self>) {
        let servers = crate::servers::load().servers;
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone()).or_else(|| (servers.len() == 1).then(|| servers[0].clone()));
        let Some(server) = server else {
            let _ = window.prompt(
                gpui::PromptLevel::Info,
                "Which server?",
                Some("Open the session's harness on the server (Remotes in the title bar), then Move to Server from that window."),
                &["OK"],
                cx,
            );
            return;
        };
        let detail = format!(
            "Its worktrees go to {name} at the same commits, with what isn't committed, and {}'s conversation with them. Nothing is pushed to GitHub. The copies on this Mac stay as they are. Then it resumes on {name}.",
            launch.provider.name(),
            name = server.name()
        );
        let Some(page) = self.session(session, cx).cloned() else { return };
        if page.read(cx).moving.is_some() {
            return;
        }
        let answer = window.prompt(gpui::PromptLevel::Info, &format!("Move this session to {}?", server.name()), Some(&detail), &["Move", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            // The page is covered until the move ends; the step it's on is
            // read from the move as it goes.
            let title = format!("Moving to {}", server.name());
            let step = std::sync::Arc::new(std::sync::Mutex::new("Starting".to_string()));
            let started = cx
                .update(|window, cx| {
                    page.update(cx, |page, cx| {
                        if page.moving.is_some() {
                            return false;
                        }
                        page.moving = Some((title.clone(), "Starting".into()));
                        cx.notify();
                        true
                    }) && {
                        // Keys would still reach the terminal under the cover.
                        window.blur(cx);
                        true
                    }
                })
                .unwrap_or(false);
            if !started {
                return;
            }
            let task = cx.background_executor().spawn({
                let step = step.clone();
                async move {
                    crate::session_move::move_to(&launch, &server, &|now| {
                        if let Ok(mut s) = step.lock() {
                            *s = now;
                        }
                    })
                }
            });
            let ticker = cx.spawn({
                let page = page.downgrade();
                let step = step.clone();
                async move |cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                    let now = step.lock().map(|s| s.clone()).unwrap_or_default();
                    let alive = page
                        .update(cx, |page, cx| {
                            if let Some((_, shown)) = page.moving.as_mut() {
                                if *shown != now {
                                    *shown = now;
                                    cx.notify();
                                }
                            }
                        })
                        .is_ok();
                    if !alive {
                        return;
                    }
                }
            });
            let moved = task.await;
            drop(ticker);
            page.update(cx, |page, cx| {
                page.moving = None;
                cx.notify();
            });
            this.update_in(cx, |this, window, cx| match moved {
                Ok(launch) => {
                    if let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(session)) {
                        this.remove_tab(index, cx);
                    }
                    let folder = launch.harness_path.clone();
                    let kind = Kind::from_provider(launch.provider);
                    this.open_session(kind, folder, Some(launch), window, cx);
                }
                Err(error) => {
                    let _ = window.prompt(gpui::PromptLevel::Warning, "Couldn't move the session", Some(&error), &["OK"], cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a session in a tab of its own: a terminal in `folder`, or a
    /// launch's start script.
    fn open_session(&mut self, kind: Kind, folder: PathBuf, launch: Option<crate::launch::Launch>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_session_at(kind, folder, launch, None, None, None, window, cx);
    }

    /// As `open_session`, for a plain session on `server`: `folder` is a
    /// path there. A plain Claude Code session gets a conversation ID of its
    /// own (or `claude_id`, reopening one), so it can be saved and resumed.
    fn open_session_on(&mut self, kind: Kind, folder: PathBuf, launch: Option<crate::launch::Launch>, server: Option<crate::servers::Server>, claude_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_session_at(kind, folder, launch, server, claude_id, None, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_session_at(
        &mut self,
        kind: Kind,
        folder: PathBuf,
        launch: Option<crate::launch::Launch>,
        server: Option<crate::servers::Server>,
        claude_id: Option<String>,
        insert_at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let claude_id = (kind.is_agent() && launch.is_none()).then(|| claude_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()));
        let background = launch.as_ref().is_some_and(|l| l.unattended.is_some());
        if let Some(launch) = &launch {
            launch.refresh_hooks();
        }
        let task = session::spawn_terminal(kind, folder.clone(), launch.as_ref(), server.as_ref(), claude_id.as_deref(), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let builder = match task.await {
                Ok(builder) => builder,
                Err(error) => {
                    eprintln!("Couldn't start the terminal: {error:#}");
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| {
                let id = this.next_session;
                this.next_session += 1;
                let shortcut_place = launch
                    .as_ref()
                    .map(|l| (l.org.clone(), l.harness_repo.clone()))
                    .or_else(|| {
                        let org = this.org.as_ref()?;
                        let harness = this
                            .projects
                            .first()
                            .map(|p| p.id.clone())
                            .or_else(|| crate::projects::harness_repos(org).into_iter().next())?;
                        Some((org.clone(), harness))
                    });
                let page = cx.new(|cx| {
                    let mut page = SessionPage::new(id, kind, folder, launch, server, builder, window, cx);
                    page.claude_id = claude_id;
                    if let Some((org, harness)) = shortcut_place {
                        page.set_shortcut_place(&org, &harness, cx);
                    }
                    page
                });
                this._subscriptions.push(cx.subscribe(&page, |this, _, _: &Changed, cx| {
                    this.sync_reviewing(cx);
                    cx.notify();
                }));
                this._subscriptions.push(cx.subscribe_in(&page, window, move |this, page, event: &crate::work_panel::WorkEvent, window, cx| {
                    let (launch, kind, location, claude_id, saved_key) = {
                        let p = page.read(cx);
                        (p.launch.clone(), p.kind, p.location(), p.claude_id.clone(), p.saved_key())
                    };
                    if let (crate::work_panel::WorkEvent::MoveToServer, Some(launch)) = (event, launch.clone()) {
                        this.move_to_server(id, launch, window, cx);
                        return;
                    }
                    let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(id)) else { return };
                    let custom_name = this.tabs[index].name.clone();
                    this.remove_tab(index, cx);
                    match event {
                        // Resume / Try Again: a new terminal in its place, agent carrying on.
                        crate::work_panel::WorkEvent::Resume => {
                            if let (Some(key), Some(name)) = (saved_key, custom_name) {
                                this.session_names.insert(key, name);
                            }
                            match launch {
                                Some(launch) => {
                                    let folder = launch.harness_path.clone();
                                    let kind = Kind::from_provider(launch.provider);
                                    this.open_session_at(kind, folder, Some(launch), None, None, Some(index), window, cx);
                                }
                                None => {
                                    this.open_session_at(kind, location.path, None, location.server, claude_id, Some(index), window, cx);
                                }
                            }
                        }
                        // Forget (or after Finish): the pilot's record of it goes; its files stay.
                        crate::work_panel::WorkEvent::Forget => {
                            if let Some(launch) = launch {
                                launch.remove_dir();
                            }
                        }
                        crate::work_panel::WorkEvent::MoveToServer => {}
                    }
                }));
                this._subscriptions.push(cx.subscribe_in(&page, window, |this, _, event: &crate::review_panel::ExplainPr, window, cx| {
                    this.open_explain(event.0.clone(), event.1.clone(), window, cx)
                }));
                this._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::harness::OpenDoc, cx| {
                    this.drawers.clear();
                    let id = event.0.path.clone();
                    this.open_drawer(DrawerItem::Doc(event.0.clone()), id, cx);
                }));
                // A review's PR sidebar: Related's issues and PRs open in
                // their drawers, its sessions in their tabs.
                this._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::pull_page::OpenLinked, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::linked(event), cx);
                }));
                this._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::pull_page::OpenPull, cx| {
                    this.drawers.clear();
                    this.open_item(ItemLink::pull(&event.0), cx);
                }));
                this._subscriptions.push(cx.subscribe_in(&page, window, |this, _, event: &crate::issues::ShowSession, window, cx| this.show_session_tab(event.0, window, cx)));
                this.sessions.push(page);
                this.sync_reviewing(cx);
                this.next_tab += 1;
                // A name it was given before a relaunch comes back with it.
                let name = this.session(id, cx).and_then(|p| p.read(cx).saved_key()).and_then(|key| this.session_names.remove(&key));
                let tab = Tab { id: this.next_tab, nav: Nav::Session(id), name, page: Page::None };
                // A review takes over its PR's page tab, where it stood, so
                // the PR has one tab: the review's shows the PR as well.
                let subject = this.session(id, cx).and_then(|p| p.read(cx).launch.as_ref().filter(|l| l.flow == crate::launch::Flow::Review).and_then(|l| l.subject.clone()));
                let pull_tab = subject.and_then(|s| this.tabs.iter().position(|t| matches!(&t.page, Page::Pull(p) if p.read(cx).pr_id() == s.id || p.read(cx).key() == crate::issues::related_key(&s.repo, s.number))));
                if let Some(at) = pull_tab {
                    let was_showing = this.active == at;
                    let name = tab.name.clone().or_else(|| this.tabs[at].name.clone());
                    this.tabs[at] = Tab { name, ..tab };
                    let reopened = this.reopening > 0;
                    if reopened {
                        this.reopening -= 1;
                        this.seen.insert(id, chrono::Local::now());
                    }
                    if (!reopened && !background) || was_showing {
                        this.drawers.clear();
                        this.activate(at, window, cx);
                    }
                    cx.notify();
                    return;
                }
                let at = insert_at.map(|i| i.min(this.tabs.len())).unwrap_or(this.tabs.len());
                this.tabs.insert(at, tab);
                // Sessions reopened at launch or started unattended by the schedule
                // open in the background without stealing focus or switching tabs.
                if this.reopening > 0 {
                    this.reopening -= 1;
                    // Coming back at launch isn't news: it starts as seen.
                    this.seen.insert(id, chrono::Local::now());
                    let reopened = this.session(id, cx).and_then(|p| p.read(cx).saved_key());
                    if reopened.is_some() && reopened == this.show_on_reopen {
                        this.show_on_reopen = None;
                        this.drawers.clear();
                        this.activate(at, window, cx);
                    }
                    cx.notify();
                } else if background {
                    cx.notify();
                } else {
                    this.drawers.clear();
                    this.activate(at, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    // MARK: Launching, as Gannin starts sessions

    /// The active harness repo in this window (`project`, else first project).
    fn active_harness(&self) -> Option<String> {
        self.project.clone().or_else(|| self.projects.first().map(|p| p.id.clone()))
    }

    /// The connected harness folder (local or on a remote server) for browsing
    /// and uploading files.
    fn active_harness_target(&self) -> Option<crate::harness_files::HarnessTarget> {
        if let Some(opened) = &self.folder {
            let server = opened.location.server.clone();
            let found = self
                .org
                .as_deref()
                .zip(self.project.as_deref())
                .and_then(|(org, proj)| opened.harnesses.iter().find(|h| h.repo_id(org).eq_ignore_ascii_case(proj)))
                .or_else(|| opened.harnesses.first());
            if let Some(h) = found {
                let label = h
                    .name
                    .clone()
                    .or_else(|| h.repo.as_deref().map(|r| r.rsplit('/').next().unwrap_or(r).to_string()))
                    .unwrap_or_else(|| h.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Harness".into()));
                return Some(crate::harness_files::HarnessTarget { root: h.path.clone(), server, label });
            }
            return Some(crate::harness_files::HarnessTarget { root: opened.location.path.clone(), server, label: opened.location.name() });
        }
        let org = self.org.as_deref()?;
        let harness = self.active_harness()?;
        let root = crate::launch::harness_path(org, &harness);
        if !root.exists() {
            return None;
        }
        let label = harness.rsplit('/').next().unwrap_or(&harness).to_string();
        Some(crate::harness_files::HarnessTarget { root, server: None, label })
    }

    /// Unique harness repos known in this window's folder and org config.
    fn known_harnesses(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |repo: String| {
            if !out.iter().any(|r| r.eq_ignore_ascii_case(&repo)) {
                out.push(repo);
            }
        };
        for p in &self.projects {
            push(p.id.clone());
        }
        if let Some(h) = self.project.clone() {
            push(h);
        }
        if let Some(org) = self.org.as_deref() {
            for r in crate::projects::harness_repos(org) {
                push(r);
            }
        }
        out
    }

    /// The harness that covers `repo`: the project whose repos include it,
    /// else the org's first.
    fn harness_for(&self, repo: &str) -> Option<String> {
        self.projects.iter().find(|p| p.repos.iter().any(|r| r == repo)).or(self.projects.first()).map(|p| p.id.clone())
    }

    /// Best open window (`None` = `self`) and harness repo for reviewing `repo`.
    fn review_target(&self, repo: &str, cx: &App) -> Option<(Option<gpui::WindowHandle<Workspace>>, String)> {
        let mut best = self.review_fit(repo).zip(self.harness_for(repo)).map(|(fit, harness)| (None, fit, harness));
        for h in cx.windows().into_iter().filter(|h| Some(*h) != self.window_handle).filter_map(|w| w.downcast::<Workspace>()) {
            if let Ok(ws) = h.read(cx) {
                if let Some((fit, harness)) = ws.review_fit(repo).zip(ws.harness_for(repo)) {
                    if best.as_ref().is_none_or(|(_, b, _)| fit > *b) {
                        best = Some((Some(h), fit, harness));
                    }
                }
            }
        }
        best.map(|(h, _, harness)| (h, harness))
    }

    /// Whether this window's folder is on a server, where sessions are meant to run.
    fn on_server(&self) -> bool {
        self.folder.as_ref().is_some_and(|f| f.location.server.is_some())
    }

    /// Where a repo's harness is for this window: its server (None for this
    /// Mac) and the harness's path there, as `new_launch` would use.
    fn place_for(&self, repo: &str) -> Option<(Option<crate::servers::Server>, PathBuf)> {
        let org = self.org.clone()?;
        let harness = self.harness_for(repo)?;
        let path = self
            .folder
            .as_ref()
            .and_then(|f| f.harnesses.iter().find(|h| h.repo_id(&org).eq_ignore_ascii_case(&harness)))
            .map(|h| h.path.clone())
            .unwrap_or_else(|| crate::launch::harness_path(&org, &harness));
        Some((self.folder.as_ref().and_then(|f| f.location.server.clone()), path))
    }

    /// Another window that suits the work better than this one by `fit`
    /// (whether its harness covers it, and whether it's on a server): the
    /// schedule runs in the first window, whose folder may be on this Mac
    /// while the harness the work needs is open on a server in another.
    fn better_window(&self, fit: impl Fn(&Workspace) -> Option<(bool, bool)>, cx: &App) -> Option<gpui::WindowHandle<Workspace>> {
        let own = fit(self);
        let best = cx
            .windows()
            .into_iter()
            .filter(|h| Some(*h) != self.window_handle)
            .filter_map(|h| h.downcast::<Workspace>())
            .filter_map(|w| w.read(cx).ok().and_then(|ws| fit(ws)).map(|f| (w, f)))
            .max_by_key(|(_, f)| *f)?;
        own.is_none_or(|own| best.1 > own).then_some(best.0)
    }

    /// The PRs with a review session in a tab, by id: whether it's running.
    fn reviewing(&self, cx: &App) -> HashMap<String, bool> {
        self.sessions
            .iter()
            .filter_map(|s| {
                let s = s.read(cx);
                let launch = s.launch.as_ref().filter(|l| l.flow == crate::launch::Flow::Review)?;
                Some((launch.subject.as_ref()?.id.clone(), s.state != State::Ended))
            })
            .fold(HashMap::new(), |mut map, (id, running)| {
                *map.entry(id).or_insert(false) |= running;
                map
            })
    }

    /// Tells the PR tables which PRs have a review session open, and the
    /// Issues and PR tables which rows other sessions relate to.
    fn sync_reviewing(&mut self, cx: &mut Context<Self>) {
        let reviewing = self.reviewing(cx);
        let related = self.related_sessions(cx);
        for tab in &self.tabs {
            match &tab.page {
                Page::Prs(page) => {
                    let (reviewing, related) = (reviewing.clone(), related.clone());
                    page.update(cx, |page, cx| {
                        page.set_reviewing(reviewing, cx);
                        page.set_related(related, cx);
                    });
                }
                Page::Issues(page) => {
                    let related = related.clone();
                    page.update(cx, |page, cx| page.set_related(related, cx));
                }
                Page::Pull(page) => {
                    let key = page.read(cx).key();
                    let mine = related.get(&key).cloned().unwrap_or_default();
                    let (repo, number, url) = page.read(cx).place();
                    let local = self.issues.read(cx).about_pull(&repo, number, &url);
                    page.update(cx, |page, cx| {
                        page.set_related(mine, cx);
                        page.set_local(local, cx);
                    });
                }
                _ => {}
            }
        }
    }

    /// The sessions open in this window by the issue or PR they relate to,
    /// keyed "owner/repo#123": each launched session's subject, and the
    /// PRs it opened (from its `pr` hook file).
    fn related_sessions(&self, cx: &App) -> HashMap<String, Vec<crate::issues::Related>> {
        use crate::launch::Flow;
        let mut map: HashMap<String, Vec<crate::issues::Related>> = HashMap::new();
        for session in &self.sessions {
            let page = session.read(cx);
            let Some(launch) = page.launch.as_ref() else { continue };
            let base = crate::issues::Related {
                session: page.id,
                label: "",
                name: page.title(cx),
                running: page.state != State::Ended,
                review: launch.flow == Flow::Review,
            };
            if let Some(subject) = &launch.subject {
                let label = match launch.flow {
                    Flow::Work => "Working on it",
                    Flow::Review => "Reviewing",
                    Flow::Plan => "Planning",
                    Flow::QuickChange => "Quick change",
                    Flow::Ask => "Asking",
                };
                map.entry(crate::issues::related_key(&subject.repo, subject.number)).or_default().push(crate::issues::Related { label, ..base.clone() });
            }
            // "https://github.com/owner/repo/pull/12" for each PR it opened.
            for url in launch.pull_requests() {
                let Some(rest) = url.trim().split("github.com/").nth(1) else { continue };
                let Some((repo, number)) = rest.split_once("/pull/") else { continue };
                let Some(number) = number.split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<i64>().ok()) else { continue };
                let key = crate::issues::related_key(repo, number);
                let list = map.entry(key).or_default();
                if !list.iter().any(|r| r.session == page.id) {
                    list.push(crate::issues::Related { label: "PR opened", review: false, ..base.clone() });
                }
            }
        }
        map
    }

    /// A PR's page in a tab after the current one, or its tab when it's
    /// open already.
    fn open_pull_page(&mut self, pr: PrItem, window: &mut Window, cx: &mut Context<Self>) {
        self.drawers.clear();
        // A PR being reviewed: its page is the review's tab.
        if self.show_session(&pr.id, crate::launch::Flow::Review, window, cx) {
            return;
        }
        if let Some(index) = self.tabs.iter().position(|t| matches!(&t.page, Page::Pull(p) if p.read(cx).pr_id() == pr.id)) {
            self.activate(index, window, cx);
            return;
        }
        let Some(org) = self.org.clone() else { return };
        let key = crate::issues::related_key(&pr.repo, pr.number);
        let related = self.related_sessions(cx).remove(&key).unwrap_or_default();
        let (pr_repo, pr_number, pr_url) = (pr.repo.clone(), pr.number, pr.url.clone());
        let page = cx.new(|cx| crate::pull_page::PullPage::new(pr, org, cx));
        // It shows as the review panel with the PR merged in, the same page
        // a review of it has.
        let panel = cx.new(|cx| crate::review_panel::ReviewPanel::for_pull(&page, window, cx));
        page.update(cx, |p, cx| p.set_merged(panel, cx));
        let local = self.issues.read(cx).about_pull(&pr_repo, pr_number, &pr_url);
        page.update(cx, |p, cx| {
            p.set_related(related, cx);
            p.set_local(local, cx);
        });
        let number = self.tabs.iter().filter_map(|t| match t.nav {
            Nav::Pull(n) => Some(n),
            _ => None,
        }).max().map_or(0, |n| n + 1);
        let tab = Tab { id: self.next_tab, nav: Nav::Pull(number), name: None, page: Page::Pull(page) };
        self.next_tab += 1;
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        let subscriptions = Self::watch(&tab.page, window, cx);
        self._subscriptions.extend(subscriptions);
        self.tabs.insert(at, tab);
        self.activate(at, window, cx);
    }

    /// Switches to the tab of a session in this window.
    fn show_session_tab(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
            self.drawers.clear();
            self.activate(index, window, cx);
        }
    }

    /// The tab already showing a launch about `subject_id` of this flow.
    fn session_for(&self, subject_id: &str, flow: crate::launch::Flow, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| match tab.nav {
            Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref()).is_some_and(|l| {
                l.flow == flow && l.subject.as_ref().is_some_and(|s| s.id == subject_id)
            }),
            _ => false,
        })
    }

    /// A launch the pilot started before about `subject_id` (in an earlier
    /// run), to resume.
    /// The work session (Work on This or a quick change) that opened `pr`:
    /// open in a tab, else kept from before, where this window runs
    /// sessions (on this Mac or its server).
    fn work_session_for_pr(&self, pr: &PrItem, cx: &App) -> Option<crate::launch::Launch> {
        let opened = |l: &crate::launch::Launch| l.pull_requests().iter().any(|u| crate::launch::is_pull_url(u, &pr.repo, pr.number));
        if let Some(open) = self.sessions.iter().filter_map(|s| s.read(cx).launch.clone()).find(|l| opened(l)) {
            return Some(open);
        }
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
        crate::launch::opened_pull(&pr.repo, pr.number).filter(|l| l.server == server)
    }

    /// Shows a launch's tab, or opens it again, claude resuming.
    fn resume_launch(&mut self, launch: crate::launch::Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.drawers.clear();
        let open = self.tabs.iter().position(|t| matches!(t.nav, Nav::Session(id) if self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref()).is_some_and(|l| l.id == launch.id)));
        match open {
            Some(index) => self.activate(index, window, cx),
            None => {
                let folder = launch.harness_path.clone();
                let kind = Kind::from_provider(launch.provider);
                self.open_session(kind, folder, Some(launch), window, cx);
            }
        }
    }

    fn saved_launch(subject_id: &str, flow: crate::launch::Flow) -> Option<crate::launch::Launch> {
        crate::launch::saved().into_iter().find(|l| l.flow == flow && l.subject.as_ref().is_some_and(|s| s.id == subject_id))
    }

    /// Shows a session about the subject if there is one (opening it again
    /// from an earlier run), and says whether it did.
    fn show_session(&mut self, subject_id: &str, flow: crate::launch::Flow, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(index) = self.session_for(subject_id, flow, cx) {
            self.drawers.clear();
            self.activate(index, window, cx);
            return true;
        }
        // An earlier run, only where this window runs sessions: one that ran
        // on this Mac isn't reopened from a server's window, or the reverse.
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
        let earlier = crate::launch::saved().into_iter().find(|l| l.flow == flow && l.server == server && l.subject.as_ref().is_some_and(|s| s.id == subject_id));
        if let Some(launch) = earlier {
            self.drawers.clear();
            let folder = launch.harness_path.clone();
            let kind = Kind::from_provider(launch.provider);
            self.open_session(kind, folder, Some(launch), window, cx);
            return true;
        }
        false
    }

    /// Prepares a launch's files and opens it.
    /// Starts a launch, after checking the harness is on its default
    /// branch: sessions read the team's instructions from it, so one left
    /// on another branch or a detached commit would start on stale ones.
    /// Then it asks: switch it back (and pull) and start, start anyway, or
    /// not start.
    fn start_launch(&mut self, launch: crate::launch::Launch, brief: &str, prompt: &str, disallow_edits: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Never start while the window's folder isn't open: `new_launch`
        // takes the server and harness from it, so a mini window still
        // opening (or that failed to) would run the session on this Mac.
        if self.folder.is_none() {
            if let Some(saved) = self.saved_folder.clone() {
                if launch.unattended.is_none() {
                    self.folder_not_open(saved, window, cx);
                }
                return;
            }
        }
        // On a server, the harness checked is there: its start script pulls it.
        if launch.server.is_some() {
            return self.start_now(launch, brief, prompt, disallow_edits, window, cx);
        }
        let (brief, prompt) = (brief.to_string(), prompt.to_string());
        let harness = launch.harness_path.clone();
        let check = cx.background_executor().spawn(async move { crate::launch::harness_branch(&harness) });
        let unattended = launch.unattended.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let found = check.await;
            this.update_in(cx, |this, window, cx| {
                // Nobody's there to answer for a scheduled start: it goes ahead.
                let Some(off) = found.filter(|_| !unattended) else {
                    return this.start_now(launch, &brief, &prompt, disallow_edits, window, cx);
                };
                let place = launch.harness_path.display().to_string().replace(&std::env::var("HOME").unwrap_or_default(), "~");
                let detail = format!(
                    "{place} is {}, not on {}, so this session would read the team's instructions as they are there, not the latest.{}",
                    off.on,
                    off.default,
                    if off.clean { "" } else { "\n\nIt has changes to tracked files, so it can't be switched here: put it back on its default branch yourself, or start anyway." }
                );
                let buttons: &[&str] = if off.clean { &["Switch and Start", "Start Anyway", "Cancel"] } else { &["Start Anyway", "Cancel"] };
                let answer = window.prompt(gpui::PromptLevel::Warning, &format!("The harness isn't on {}", off.default), Some(&detail), buttons, cx);
                let clean = off.clean;
                let default = off.default.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let choice = answer.await.ok();
                    let (switch, start) = match (clean, choice) {
                        (true, Some(0)) => (true, true),
                        (true, Some(1)) | (false, Some(0)) => (false, true),
                        _ => (false, false),
                    };
                    if !start {
                        return;
                    }
                    if switch {
                        let harness = launch.harness_path.clone();
                        let switched = cx.background_executor().spawn(async move { crate::launch::switch_harness(&harness, &default) }).await;
                        if let Err(error) = switched {
                            this.update_in(cx, |_, window, cx| {
                                let _ = window.prompt(gpui::PromptLevel::Critical, "Couldn't switch the harness", Some(&error), &["OK"], cx);
                            })
                            .ok();
                            return;
                        }
                    }
                    this.update_in(cx, |this, window, cx| this.start_now(launch, &brief, &prompt, disallow_edits, window, cx)).ok();
                })
                .detach();
            })
            .ok();
        })
        .detach();
    }

    fn start_now(&mut self, launch: crate::launch::Launch, brief: &str, prompt: &str, disallow_edits: bool, window: &mut Window, cx: &mut Context<Self>) {
        let workflow = self.launch_workflows.remove(&launch.id);
        let gate = workflow.as_ref().is_some_and(|w| !w.steps_when(crate::workflows::When::Local).is_empty());
        if let Err(error) = launch.prepare(brief, prompt, disallow_edits, gate) {
            if launch.unattended.is_none() {
                let _ = window.prompt(gpui::PromptLevel::Critical, "Couldn't start the session", Some(&error.to_string()), &["OK"], cx);
            } else {
                eprintln!("Couldn't start scheduled session {}: {error}", launch.id);
            }
            return;
        }
        if let Some(workflow) = workflow {
            self.start_workflow(&launch, workflow, cx);
        }
        if launch.unattended.is_none() {
            self.drawers.clear();
        }
        let folder = launch.harness_path.clone();
        let kind = Kind::from_provider(launch.provider);
        self.open_session(kind, folder, Some(launch), window, cx);
    }

    /// Keeps the workflow with the session, and runs its prepare steps
    /// while the start script waits (`preparing`), adding their notes to the
    /// brief.
    fn start_workflow(&mut self, launch: &crate::launch::Launch, workflow: crate::workflows::Workflow, cx: &mut Context<Self>) {
        use crate::work_flow::{prepare, write_run, Run};
        let dir = launch.dir();
        let _ = std::fs::write(dir.join("workflow.json"), serde_json::to_vec_pretty(&workflow).unwrap_or_default());
        let has_prepare = workflow.steps_when(crate::workflows::When::Prepare).iter().any(|s| s.command.is_none());
        write_run(&dir, &Run { workflow: workflow.name.clone(), prepare: if has_prepare { "running".into() } else { "skipped".into() }, ..Default::default() });
        if !has_prepare {
            return;
        }
        let _ = std::fs::write(dir.join("preparing"), "");
        let harness = launch.harness_path.clone();
        cx.background_executor()
            .spawn(async move {
                let specialists = crate::workflows::specialists(&harness);
                let brief = std::fs::read_to_string(dir.join("brief.md")).unwrap_or_default();
                let notes = prepare(&harness, &brief, &workflow, &specialists);
                let _ = std::fs::write(dir.join("brief.md"), format!("{brief}{notes}"));
                if let Some(mut run) = crate::work_flow::read_run(&dir) {
                    run.prepare = "done".into();
                    write_run(&dir, &run);
                }
                let _ = std::fs::remove_file(dir.join("preparing"));
            })
            .detach();
    }

    /// A session asked for before the window's folder is open: still
    /// opening, or it couldn't be, with Try Again for that.
    fn folder_not_open(&mut self, saved: crate::folders::Location, window: &mut Window, cx: &mut Context<Self>) {
        let place = saved.place();
        if self.opening.is_some() {
            let _ = window.prompt(gpui::PromptLevel::Info, &format!("Still opening {place}"), Some("Sessions run where the window's folder is. Start it again once the folder's open."), &["OK"], cx);
            return;
        }
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("{place} isn't open"),
            Some("Sessions run where the window's folder is, and it couldn't be opened."),
            &["Try Again", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.open_folder(saved, true, window, cx)).ok();
            }
        })
        .detach();
    }

    fn no_harness(window: &mut Window, cx: &mut App) {
        let _ = window.prompt(
            gpui::PromptLevel::Info,
            "No harness for this org",
            Some("Sessions run in the org's harness. Pick or create it in Gannin's org Settings, under Harness."),
            &["OK"],
            cx,
        );
    }

    /// Work on This: starts an agent on the issue in the harness, with Gannin's
    /// brief and opening prompt; or shows the session it already has.
    fn work_on_as(&mut self, issue: IssueItem, provider: Option<crate::agent::Provider>, window: &mut Window, cx: &mut Context<Self>) {
        self.work_on_with_agent(issue, provider, None, None, window, cx);
    }

    fn work_on_with_agent(&mut self, issue: IssueItem, provider: Option<crate::agent::Provider>, model: Option<String>, unattended: Option<u32>, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        use crate::launch::{self, Flow, Subject};
        if unattended.is_none() && self.show_session(&issue.id, Flow::Work, window, cx) {
            return None;
        }
        // The schedule never starts a second session on an issue.
        if unattended.is_some() && (self.session_for(&issue.id, Flow::Work, cx).is_some() || Self::saved_launch(&issue.id, Flow::Work).is_some()) {
            return None;
        }
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness_for(&issue.repo)) else {
            if unattended.is_none() {
                Self::no_harness(window, cx);
            }
            return None;
        };
        let branch = launch::issue_branch(issue.number, &issue.title);
        let reference = format!("{}#{}", issue.repo, issue.number);
        let subject = Subject { id: issue.id.clone(), repo: issue.repo.clone(), number: issue.number, title: issue.title.clone(), url: issue.url.clone() };
        let mut launch = self.new_launch(Flow::Work, format!("#{} {}", issue.number, issue.title), &org, &harness, branch.clone(), Some(subject));
        if let Some(provider) = provider {
            launch.provider = provider;
        }
        launch.model = model;
        launch.unattended = unattended;
        let text = detail::load_text(&org, &issue.id);
        let parent = issue.parent_id.as_deref().and_then(|id| self.issues.read(cx).issue(id));
        let mut brief = work_brief(&issue, text.as_ref(), parent.as_ref(), &launch);
        let prompt = launch::opening_prompt(&reference, &issue.title, &branch);
        // Your workflow for Work on This; Gannin's own runs the session alone.
        let workflow = crate::workflows::default_for("work", Some(&launch.harness_path));
        if !workflow.is_built_in() {
            let specialists = crate::workflows::specialists(&launch.harness_path);
            brief.push_str(&crate::work_flow::brief_section(&workflow, &specialists));
            self.launch_workflows.insert(launch.id.clone(), workflow);
        }
        if unattended.is_some() {
            brief.push_str(crate::schedule::UNATTENDED);
        }
        // Scouted when it was scheduled: its notes and decisions are in the
        // brief, so the workflow's prepare steps needn't run again.
        if let Some(prepared) = self.prepared.clone() {
            brief.push_str(&prepared);
            if let Some(workflow) = self.launch_workflows.get_mut(&launch.id) {
                let kinds: Vec<crate::workflows::When> = workflow.staged().iter().map(|(k, _)| *k).collect();
                let mut k = kinds.into_iter();
                workflow.stages.retain(|_| k.next() != Some(crate::workflows::When::Prepare));
            }
        }
        let id = launch.id.clone();
        if let Some(work_prompt) = crate::projects::work_prompt(&org) {
            let local_harness = launch.server.is_none().then(|| launch.harness_path.clone());
            let org_bg = org.clone();
            let harness_bg = harness.clone();
            let reference_bg = reference.clone();
            let title_bg = issue.title.clone();
            let url_bg = issue.url.clone();
            let repo_bg = issue.repo.clone();
            let number_bg = issue.number;
            let branch_bg = branch.clone();
            cx.spawn_in(window, async move |this, cx| {
                let extra = cx
                    .background_executor()
                    .spawn(async move {
                        let values = launch::PromptValues {
                            reference: &reference_bg,
                            title: &title_bg,
                            url: &url_bg,
                            repo: &repo_bg,
                            number: number_bg,
                            branch: &branch_bg,
                        };
                        launch::resolve_work_prompt(&org_bg, &harness_bg, local_harness.as_deref(), &work_prompt, &values)
                    })
                    .await;
                let prompt = launch::append_work_prompt(&prompt, &extra);
                this.update_in(cx, |this, window, cx| {
                    this.start_launch(launch, &brief, &prompt, false, window, cx);
                })
                .ok();
            })
            .detach();
            return Some(id);
        }
        self.start_launch(launch, &brief, &prompt, false, window, cx);
        Some(id)
    }

    /// Review with Claude: a session in the harness with edits disallowed,
    /// Gannin's review prompt, and its findings beside the terminal.
    fn review_pr(&mut self, pr: PrItem, window: &mut Window, cx: &mut Context<Self>) {
        self.review_pr_with(pr, None, window, cx);
    }

    /// Review with Claude, attended or started by a review window
    /// (`unattended`): that one posts by itself when it's done.
    fn review_pr_with(&mut self, pr: PrItem, unattended: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.review_subject(crate::launch::Subject { id: pr.id, repo: pr.repo, number: pr.number, title: pr.title, url: pr.url }, unattended, None, window, cx);
    }

    /// How well this window suits reviewing a PR in `repo`, for Marra to
    /// pick one: None when its org isn't the repo's or it has no harness;
    /// else whether a harness lists the repo, and whether it runs on a
    /// server (where sessions are meant to run).
    pub fn review_fit(&self, repo: &str) -> Option<(bool, bool)> {
        let owner = repo.split('/').next()?;
        if !self.org.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(owner)) || self.projects.is_empty() {
            return None;
        }
        let listed = self.projects.iter().any(|p| p.repos.iter().any(|r| r == repo));
        let on_server = self.folder.as_ref().is_some_and(|f| f.location.server.is_some());
        Some((listed, on_server))
    }

    /// Review with Claude, from Marra's Needs you: a review request.
    pub fn review_for_marra(&mut self, subject: crate::launch::Subject, window: &mut Window, cx: &mut Context<Self>) {
        self.review_subject(subject, None, None, window, cx);
    }

    /// The window to review a PR in `repo` from: one whose harness lists
    /// the repo, one on a server first (where sessions are meant to run),
    /// as Marra and the review window choose. A window being updated can't
    /// be read, so call it from outside any (deferred).
    pub fn review_window_for(repo: &str, cx: &App) -> Option<gpui::WindowHandle<Workspace>> {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<Workspace>())
            .filter_map(|w| w.read(cx).ok().and_then(|ws| ws.review_fit(repo)).map(|fit| (w, fit)))
            .max_by_key(|(_, (listed, on_server))| (*listed, *on_server))
            .map(|(w, _)| w)
    }

    /// From Marra: a session's issue in its drawer, when this window's org
    /// has it. False when it hasn't (a PR, or another org's issue), so the
    /// caller opens it on GitHub instead.
    pub fn open_subject_for_marra(&mut self, subject: &crate::launch::Subject, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let found = self.issues.read(cx).issue(&subject.id).or_else(|| self.issues.read(cx).issue_by_number(&subject.repo, subject.number));
        let Some(issue) = found else { return false };
        self.navigate(Nav::Issues, false, window, cx);
        self.push_drawer(issue, cx);
        true
    }

    /// A note's or todo's link, in this window's drawer.
    pub fn open_link(&mut self, link: &crate::links::Link, cx: &mut Context<Self>) {
        let (repo, number, pull) = match link {
            crate::links::Link::Pr { repo, number } => (repo, number, true),
            crate::links::Link::Issue { repo, number } => (repo, number, false),
            crate::links::Link::Note(_) => return,
        };
        self.open_item(ItemLink { id: None, repo: repo.clone(), number: *number as i64, title: String::new(), url: link.url().unwrap_or_default(), pull: Some(pull), open: None }, cx);
    }

    /// Finds an open session tab matching `pred`, returning its tab index and launch ID.
    fn find_open_launch(&self, pred: impl Fn(&crate::launch::Launch) -> bool, cx: &App) -> Option<(usize, String)> {
        self.tabs.iter().enumerate().find_map(|(i, tab)| match tab.nav {
            Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref()).and_then(|l| pred(l).then(|| (i, l.id.clone()))),
            _ => None,
        })
    }

    /// Starts a new session in this window's harness for a Marra reminder/todo,
    /// recording the launch ID on the todo so clicking again resumes it.
    fn start_todo_session(&mut self, todo: &crate::todos::Todo, todo_links: &[crate::links::Link], window: &mut Window, cx: &mut Context<Self>) {
        use crate::launch::{self, Flow, TodoContext, TodoLinkContext};
        let Some(org) = self.org.clone() else {
            Self::no_harness(window, cx);
            return;
        };
        let plan_harness = todo
            .plan
            .as_ref()
            .and_then(|p| self.projects.iter().find(|proj| proj.id.eq_ignore_ascii_case(&p.harness)).map(|proj| proj.id.clone()));
        let link_harness = todo_links.iter().find_map(|l| match l {
            crate::links::Link::Issue { repo, .. } | crate::links::Link::Pr { repo, .. } => self.harness_for(repo),
            crate::links::Link::Note(_) => None,
        });
        let Some(harness) = plan_harness.or(link_harness).or_else(|| self.project.clone()).or_else(|| self.projects.first().map(|p| p.id.clone())) else {
            Self::no_harness(window, cx);
            return;
        };
        let title = launch::short_title(&todo.text);
        let tab_title = if title.is_empty() { "Reminder".to_string() } else { title.clone() };
        let mut launch = self.new_launch(Flow::QuickChange, tab_title, &org, &harness, String::new(), None);
        let hex = launch.id[..4].to_lowercase();
        let slug = launch::slug(&todo.text, 32);
        launch.branch = if slug.is_empty() { format!("todo-{hex}") } else { format!("todo-{slug}-{hex}") };

        let notes_store = crate::notes::NotesStore::get(cx);
        let links: Vec<TodoLinkContext> = todo_links
            .iter()
            .filter_map(|link| match link {
                crate::links::Link::Issue { repo, number } => {
                    let cached_title = self.issues.read(cx).issue_by_number(repo, *number as i64).map(|i| i.title);
                    Some(TodoLinkContext::Issue {
                        repo: repo.clone(),
                        number: *number,
                        title: cached_title,
                        url: link.url().unwrap_or_default(),
                    })
                }
                crate::links::Link::Pr { repo, number } => Some(TodoLinkContext::Pr {
                    repo: repo.clone(),
                    number: *number,
                    url: link.url().unwrap_or_default(),
                }),
                crate::links::Link::Note(id) => notes_store
                    .read(cx)
                    .note(id)
                    .map(|n| TodoLinkContext::Note { title: n.title(), body: n.body.clone() }),
            })
            .collect();
        let due = todo.due.map(|d| crate::todos::due_label(d, todo.due_time, Local::now().naive_local()).0);
        let ctx = TodoContext {
            text: todo.text.clone(),
            notes: todo.notes.clone(),
            added: crate::todos::when(todo.added),
            due,
            plan: todo.plan.clone(),
            links,
        };
        let brief = launch::todo_brief(&ctx, &harness, &launch.harness_path, &launch.branch);
        let prompt = launch::todo_prompt(&ctx, &launch.branch);
        let launch_id = launch.id.clone();
        let todo_id = todo.id.clone();
        notes_store.update(cx, |store, cx| store.set_todo_session(&todo_id, Some(launch_id), cx));
        self.start_launch(launch, &brief, &prompt, false, window, cx);
    }

    /// Starts (or shows) a review of `pr`, `context` added to its brief
    /// (a stack's), and gives claude's session id for it: None when there's
    /// no harness for the repo.
    fn review_subject(&mut self, pr: crate::launch::Subject, unattended: Option<u32>, context: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        self.review_subject_as(pr, None, unattended, context, window, cx)
    }

    fn review_subject_as(&mut self, pr: crate::launch::Subject, provider: Option<crate::agent::Provider>, unattended: Option<u32>, context: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        self.review_subject_with(pr, provider, None, unattended, None, context, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn review_subject_with(&mut self, pr: crate::launch::Subject, provider: Option<crate::agent::Provider>, model: Option<String>, unattended: Option<u32>, from_window: Option<String>, context: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        use crate::launch::{self, Flow, Subject};
        let repo_name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo).to_string();
        if unattended.is_none() {
            let open = self.session_for(&pr.id, Flow::Review, cx).and_then(|i| match self.tabs[i].nav {
                Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref().map(|l| l.claude_id())),
                _ => None,
            });
            let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
            let existing = open.or_else(|| launch::saved().into_iter().find(|l| l.flow == Flow::Review && l.server == server && l.subject.as_ref().is_some_and(|s| s.id == pr.id)).map(|l| l.claude_id()));
            if self.show_session(&pr.id, Flow::Review, window, cx) {
                return existing;
            }
        }
        let (Some(org), Some(harness)) = (self.org.clone(), self.harness_for(&pr.repo)) else {
            if unattended.is_none() {
                Self::no_harness(window, cx);
            }
            return None;
        };
        let branch = format!("review-{}-{}", repo_name, pr.number);
        let subject = Subject { id: pr.id.clone(), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone() };
        let mut launch = self.new_launch(Flow::Review, format!("Review {}#{}", repo_name, pr.number), &org, &harness, branch.clone(), Some(subject));
        if let Some(provider) = provider {
            launch.provider = provider;
        }
        launch.model = model;
        launch.unattended = unattended;
        launch.window = from_window;
        if unattended.is_some() {
            // It posts by itself once its review is in.
            let _ = std::fs::create_dir_all(launch.dir());
            let _ = std::fs::write(launch.dir().join("auto-post"), "");
        }
        let brief = format!("# Review of {}#{}: {}\n\n{}\n{}", pr.repo, pr.number, pr.title, pr.url, context.as_deref().unwrap_or(""));
        let sensitive = crate::risk::sensitive_paths(&launch.harness_path, &pr.repo);
        let mut prompt = launch::review_prompt(&pr.repo, pr.number, &pr.title, &pr.url, &branch, &sensitive);
        if context.is_some() {
            prompt.push_str(&format!("\n\nThis PR is part of a stack reviewed in order. Read the Stack section of .worktrees/{branch}/.gannin/brief.md before reviewing: it lists the stack and what the reviews before this one raised."));
        }
        let id = launch.claude_id();
        self.start_launch(launch, &brief, &prompt, true, window, cx);
        Some(id)
    }

    /// Review Stack: walk the stack around `pr`, have the person confirm
    /// it, then review each in order.
    fn review_stack(&mut self, pr: PrItem, provider: crate::agent::Provider, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = self.stack_run.as_ref() {
            let detail = format!("{} of {} reviewed. Stop it to start another; the reviews already started keep their tabs.", run.done.len(), run.prs.len());
            let answer = window.prompt(gpui::PromptLevel::Info, "A stack is already being reviewed", Some(&detail), &["Keep Going", "Stop It"], cx);
            cx.spawn(async move |this, cx| {
                if answer.await == Ok(1) {
                    this.update(cx, |this, cx| {
                        this.stack_run = None;
                        this._stack_poll = None;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
            return;
        }
        let sheet = cx.new(|cx| crate::review_stack::ReviewStackSheet::new((pr.repo.clone(), pr.number), window, cx));
        let subscription = cx.subscribe_in(&sheet, window, move |this, _, event: &crate::review_stack::StackEvent, window, cx| {
            this.review_stack_sheet = None;
            if let crate::review_stack::StackEvent::Start(prs) = event {
                this.stack_run = Some(StackRun { prs: prs.clone(), provider, at: 0, current: None, done: Vec::new() });
                this.stack_next(window, cx);
            }
            this.focus_current(window, cx);
            cx.notify();
        });
        self.review_stack_sheet = Some((sheet, subscription));
        cx.notify();
    }

    /// Starts the stack's next review, and watches for its result to move
    /// on; ends the run after the last.
    fn stack_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.stack_run.as_ref() else { return };
        if run.at >= run.prs.len() {
            let n = run.done.len();
            self.stack_run = None;
            self._stack_poll = None;
            let answer = window.prompt(gpui::PromptLevel::Info, "Stack reviewed", Some(&format!("{n} review{} done, each in its tab. Nothing is posted until you post it from there.", if n == 1 { "" } else { "s" })), &["OK"], cx);
            cx.spawn(async move |_, _| {
                let _ = answer.await;
            })
            .detach();
            return;
        }
        let context = crate::review_stack::context(&run.prs, run.at, &run.done);
        let subject = run.prs[run.at].subject();
        let provider = run.provider;
        let Some(id) = self.review_subject_as(subject, Some(provider), None, Some(context), window, cx) else {
            // No harness for its repo: the prompt's been shown; stop here.
            self.stack_run = None;
            self._stack_poll = None;
            return;
        };
        if let Some(run) = self.stack_run.as_mut() {
            run.current = Some(id.clone());
        }
        self._stack_poll = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(10)).await;
            let read = id.clone();
            let result = cx.background_executor().spawn(async move { crate::review::read_result(&read) }).await;
            let Some(result) = result else { continue };
            this.update_in(cx, |this, window, cx| {
                if let Some(run) = this.stack_run.as_mut().filter(|r| r.current.as_deref() == Some(id.as_str())) {
                    let pr = run.prs[run.at].clone();
                    run.done.push((pr, result));
                    run.at += 1;
                    run.current = None;
                    this.stack_next(window, cx);
                }
            })
            .ok();
            return;
        }));
    }

    /// Work on This for several issues picked together: each in a tab of
    /// its own (or the session it has), after asking.
    fn work_on_many(&mut self, issues: Vec<IssueItem>, provider: crate::agent::Provider, window: &mut Window, cx: &mut Context<Self>) {
        if issues.len() == 1 {
            return self.work_on_as(issues[0].clone(), Some(provider), window, cx);
        }
        let list: Vec<String> = issues.iter().map(|i| format!("#{} {}", i.number, i.title)).collect();
        let detail = format!("{}\n\nEach runs {} in a tab of its own, in a worktree of its own. An issue with a session already shows that one.", list.join("\n"), provider.label());
        let answer = window.prompt(gpui::PromptLevel::Info, &format!("Start work on {} issues?", issues.len()), Some(&detail), &["Start Work", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| {
                    for issue in issues {
                        this.work_on_as(issue, Some(provider), window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Review for several PRs picked together: each in a tab of
    /// its own (or the review it has), after asking.
    fn review_many(&mut self, prs: Vec<PrItem>, provider: crate::agent::Provider, window: &mut Window, cx: &mut Context<Self>) {
        if prs.len() == 1 {
            let pr = &prs[0];
            self.review_subject_as(crate::launch::Subject { id: pr.id.clone(), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone() }, Some(provider), None, None, window, cx);
            return;
        }
        let list: Vec<String> = prs.iter().map(|p| format!("{}#{} {}", p.repo_name, p.number, p.title)).collect();
        let detail = format!("{}\n\nEach runs {} in a tab of its own. A PR with a review already open shows that one.", list.join("\n"), provider.label());
        let answer = window.prompt(gpui::PromptLevel::Info, &format!("Start {} reviews?", prs.len()), Some(&detail), &["Start Reviews", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| {
                    for pr in prs {
                        this.review_subject_as(crate::launch::Subject { id: pr.id.clone(), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone() }, Some(provider), None, None, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    // MARK: Updates

    /// Checks for a newer GPUI release 15 seconds after launch and every 6 hours
    /// thereafter, on signed release `.app` bundles only (never dev builds).
    pub fn start_app_updater(cx: &mut gpui::App) {
        if crate::updater::is_dev_build() {
            return;
        }
        cx.spawn(async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(15)).await;
            loop {
                let found = cx.background_executor().spawn(async move { crate::updater::check() }).await;
                if let Ok(Some(info)) = found {
                    crate::updater::set_state(crate::updater::UpdateState::Available(info));
                    let _ = cx.update(|cx| cx.refresh_windows());
                }
                cx.background_executor().timer(std::time::Duration::from_secs(6 * 3600)).await;
            }
        })
        .detach();
    }

    fn update_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        match crate::updater::state() {
            crate::updater::UpdateState::Available(info) => {
                let label = format!("Update {}", info.version);
                let clicked = info.clone();
                Some(
                    div()
                        .id("title-update-pill")
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .text_xs()
                        .bg(theme.good().opacity(0.18))
                        .text_color(theme.good())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.good().opacity(0.28)))
                        .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Install the latest Gannin GPUI update".into())).into())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.prompt_update(clicked.clone(), window, cx);
                        }))
                        .child(label)
                        .into_any_element(),
                )
            }
            crate::updater::UpdateState::Installing(stage) => Some(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .bg(theme.blue().opacity(0.16))
                    .text_color(theme.blue())
                    .child(stage)
                    .into_any_element(),
            ),
            crate::updater::UpdateState::Idle | crate::updater::UpdateState::Checking => None,
        }
    }

    fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(crate::updater::state(), crate::updater::UpdateState::Checking | crate::updater::UpdateState::Installing(_)) {
            return;
        }
        crate::updater::set_state(crate::updater::UpdateState::Checking);
        cx.refresh_windows();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { crate::updater::check() }).await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Some(info)) => {
                    crate::updater::set_state(crate::updater::UpdateState::Available(info.clone()));
                    cx.refresh_windows();
                    this.prompt_update(info, window, cx);
                }
                Ok(None) => {
                    crate::updater::set_state(crate::updater::UpdateState::Idle);
                    cx.refresh_windows();
                    let (ver, _) = crate::updater::current_version();
                    let _ = window.prompt(gpui::PromptLevel::Info, "You're up to date", Some(&format!("Gannin {ver} is the latest GPUI release.")), &["OK"], cx);
                }
                Err(error) => {
                    crate::updater::set_state(crate::updater::UpdateState::Idle);
                    cx.refresh_windows();
                    let _ = window.prompt(gpui::PromptLevel::Warning, "Couldn't check for updates", Some(&error), &["OK"], cx);
                }
            });
        })
        .detach();
    }

    fn prompt_update(&mut self, info: crate::updater::UpdateInfo, window: &mut Window, cx: &mut Context<Self>) {
        let heading = if info.title.is_empty() {
            format!("Gannin {} is available", info.version)
        } else {
            format!("Gannin {} — {}", info.version, info.title)
        };
        let mut detail = String::new();
        if !info.notes.trim().is_empty() {
            let trimmed: String = info.notes.trim().chars().take(1200).collect();
            detail.push_str(&trimmed);
            if info.notes.trim().len() > 1200 {
                detail.push_str("\n…");
            }
            detail.push_str("\n\n");
        }
        if cfg!(target_os = "macos") {
            detail.push_str("Downloads Gannin-GPUI, verifies its SHA-256 checksum and Developer ID signature, replaces Gannin.app, and relaunches.");
        } else {
            detail.push_str("Opens the Linux release download for your architecture in your browser.");
        }
        let primary = if cfg!(target_os = "macos") { "Install & Relaunch" } else { "Download" };
        let answer = window.prompt(gpui::PromptLevel::Info, &heading, Some(&detail), &[primary, "Later"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() != Some(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if cfg!(target_os = "macos") {
                    this.install_update(info, window, cx);
                } else {
                    cx.open_url(&crate::updater::download_url_for_platform(&info));
                }
            });
        })
        .detach();
    }

    fn install_update(&mut self, info: crate::updater::UpdateInfo, window: &mut Window, cx: &mut Context<Self>) {
        crate::updater::set_state(crate::updater::UpdateState::Installing("Downloading…".into()));
        cx.refresh_windows();
        let info_run = info.clone();
        let task = cx.background_executor().spawn(async move {
            crate::updater::install_and_relaunch(&info_run, |stage| {
                crate::updater::set_state(crate::updater::UpdateState::Installing(stage.to_string()));
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            // Refresh the titlebar stage pill while the background install progresses.
            let watcher = cx.spawn(async move |cx| {
                let mut last = crate::updater::state();
                while matches!(last, crate::updater::UpdateState::Installing(_)) {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    let cur = crate::updater::state();
                    if cur != last {
                        last = cur;
                        let _ = cx.update(|_, cx| cx.refresh_windows());
                    }
                }
            });
            let result = task.await;
            drop(watcher);
            let _ = this.update_in(cx, |_, window, cx| {
                if let Err(error) = result {
                    crate::updater::set_state(crate::updater::UpdateState::Available(info));
                    cx.refresh_windows();
                    let _ = window.prompt(gpui::PromptLevel::Warning, "Couldn't install update", Some(&error), &["OK"], cx);
                }
            });
        })
        .detach();
    }

    // MARK: The schedule

    /// Starts one app-level 30-second scheduler loop, independent of which
    /// window slots happen to be open (e.g., when slot 0 was closed and only
    /// `state-<n>.json` windows were restored).
    pub fn start_app_scheduler(cx: &mut gpui::App) {
        let mut sched = crate::schedule::Schedule::load();
        let before = sched.readiness.len();
        sched.readiness.retain(|_, r| r.state != "scouting");
        if sched.readiness.len() != before {
            sched.save();
        }
        cx.spawn(async move |cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(30)).await;
            let first = cx.update(|cx| cx.windows().into_iter().find_map(|w| w.downcast::<Workspace>()));
            if let Some(handle) = first {
                let _ = handle.update(cx, |ws, window, cx| ws.schedule_tick(window, cx));
            }
        })
        .detach();
    }

    /// Starts what's due, marks what was missed, moves sequences on, lets
    /// one waiting pull request through when the gap has passed, and fills
    /// review windows.
    fn schedule_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::schedule::{due, RunState, Schedule};
        let mut sched = Schedule::load();
        let before = sched.clone();
        let now = chrono::Utc::now();
        let gap = sched.settings.gap_minutes;
        // The gap: the hook writes when it last let one through.
        let gap_dir = crate::schedule::gap_dir();
        if let Some(last) = std::fs::read_to_string(gap_dir.join("last")).ok().and_then(|t| t.trim().parse::<i64>().ok()).and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
            if sched.last_pr.is_none_or(|held| held < last) {
                sched.last_pr = Some(last);
            }
        }
        if sched.last_pr.is_none_or(|last| now - last >= chrono::Duration::minutes(gap as i64)) {
            let mut waiting: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(gap_dir.join("requests"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.file_name().to_string_lossy().to_string())))
                .collect();
            waiting.sort();
            if let Some((_, id)) = waiting.first() {
                let _ = std::fs::create_dir_all(gap_dir.join("allow"));
                let _ = std::fs::write(gap_dir.join("allow").join(id), "");
                let _ = std::fs::remove_file(gap_dir.join("requests").join(id));
                sched.last_pr = Some(now);
                self.tell_session(id, "The gap since the last unattended pull request has passed: open this one now.", cx);
            }
        }
        if !sched.settings.paused_all {
            // The first tick after launch: anything whose time passed while
            // the app was closed is missed, never caught up. After that, an
            // item held for its decisions starts late, once it's ready.
            static FIRST_TICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
            let first_tick = FIRST_TICK.swap(false, std::sync::atomic::Ordering::Relaxed);
            let ready = |sched: &Schedule, id: &str| sched.readiness.get(id).is_some_and(|r| r.is_ready());
            // Issue starts.
            for i in 0..sched.starts.len() {
                let start = sched.starts[i].clone();
                if start.paused || start.run != RunState::Waiting {
                    continue;
                }
                match due(start.at, now) {
                    Some(false) if first_tick => {
                        sched.starts[i].run = RunState::Missed { at: now };
                        sched.note(&start.id, &start.issue.label(), "missed", "The app wasn't open.");
                    }
                    Some(_) if ready(&sched, &start.issue.id) => {
                        let run = self.start_scheduled(&start.issue, start.provider, start.model.clone(), gap, window, cx, now, &sched);
                        let outcome = if matches!(run, RunState::Started { .. }) { "started" } else { "failed" };
                        sched.note(&start.id, &start.issue.label(), outcome, "");
                        sched.starts[i].run = run;
                    }
                    _ => {}
                }
            }
            // Sequences: one item at a time, each at least the interval after
            // the one before started. The next is the first that's ready: one
            // still needing decisions is skipped, and comes back once it's
            // ready.
            for i in 0..sched.sequences.len() {
                let mut seq = sched.sequences[i].clone();
                if seq.paused {
                    continue;
                }
                seq.runs.resize(seq.items.len(), RunState::Waiting);
                if seq.runs.iter().any(|r| matches!(r, RunState::Started { .. })) {
                    continue;
                }
                let last = seq.runs.iter().filter_map(|r| match r {
                    RunState::Done { at, .. } => Some(*at),
                    _ => None,
                }).max();
                let earliest = last.map(|at| at + chrono::Duration::minutes(seq.interval.max(5) as i64)).unwrap_or(seq.start);
                if now < earliest {
                    continue;
                }
                if last.is_none() && first_tick && due(seq.start, now) == Some(false) {
                    seq.runs[0] = RunState::Missed { at: now };
                    seq.paused = true;
                    sched.note(&seq.id, &seq.name, "missed", "The app wasn't open at its start.");
                    sched.sequences[i] = seq;
                    continue;
                }
                let Some(next) = (0..seq.items.len()).find(|&n| seq.runs[n] == RunState::Waiting && ready(&sched, &seq.items[n].id)) else { continue };
                let item = seq.items[next].clone();
                seq.runs[next] = self.start_scheduled(&item, seq.provider, seq.model.clone(), gap, window, cx, now, &sched);
                // A failed item pauses the sequence, so later ones don't pile up.
                if matches!(seq.runs[next], RunState::Failed { .. }) {
                    seq.paused = true;
                }
                sched.note(&seq.id, &item.label(), if seq.paused { "failed" } else { "started" }, &seq.name);
                sched.sequences[i] = seq;
            }
            // Scouting what's been scheduled and not scouted yet.
            self.start_scouts(&mut sched, cx);
            // Recurring prompts.
            let today = chrono::Local::now().date_naive();
            let weekday = chrono::Datelike::weekday(&today).num_days_from_monday();
            for i in 0..sched.prompts.len() {
                let prompt = sched.prompts[i].clone();
                if prompt.paused || !prompt.weekdays.contains(&weekday) || prompt.last == Some(today) {
                    continue;
                }
                match due(crate::schedule::at(today, prompt.start), now) {
                    Some(true) => {
                        let started = self.start_prompt(&prompt, window, cx);
                        sched.prompts[i].last = Some(today);
                        sched.note(&prompt.id, &prompt.name, if started { "started" } else { "failed" }, "");
                    }
                    Some(false) => {
                        sched.prompts[i].last = Some(today);
                        sched.note(&prompt.id, &prompt.name, "missed", "The app wasn't open.");
                    }
                    None => {}
                }
            }
            // Review windows: first drive follow-up rounds on PRs already in
            // auto-review (continuing outside window hours when configured),
            // then fill any remaining review-window slots with new PRs.
            let active_windows: Vec<crate::schedule::ReviewWindow> = sched.windows_now(chrono::Local::now()).into_iter().cloned().collect();
            self.process_auto_re_reviews(&sched.settings, &active_windows, window, cx);
            if !active_windows.is_empty() {
                self.fill_review_window(sched.settings.reviews_at_once, gap, &active_windows, window, cx);
            }
        }
        if sched != before {
            sched.save();
        }
        // Done: started runs whose work is complete, checked off the main
        // thread every couple of minutes.
        self.schedule_ticks += 1;
        if self.schedule_ticks % 4 == 0 {
            self.check_scheduled_done(cx);
        }
    }

    /// Starts a scheduled issue unattended, with what scouting it found and
    /// the decisions made in its brief.
    #[allow(clippy::too_many_arguments)]
    fn start_scheduled(&mut self, issue: &crate::schedule::IssueRef, provider: Option<crate::agent::Provider>, model: Option<String>, gap: u32, window: &mut Window, cx: &mut Context<Self>, now: chrono::DateTime<chrono::Utc>, sched: &crate::schedule::Schedule) -> crate::schedule::RunState {
        use crate::schedule::RunState;
        let find_issue = |ws: &Workspace, cx: &App| ws.issues.read(cx).issue(&issue.id);
        let item = find_issue(self, cx).or_else(|| {
            cx.windows()
                .into_iter()
                .filter_map(|w| w.downcast::<Workspace>())
                .find_map(|w| w.read(cx).ok().and_then(|ws| find_issue(ws, cx)))
        });
        let Some(item) = item else {
            return RunState::Failed { reason: "The issue isn't in any open window's org.".into(), at: now };
        };
        let prepared = sched.readiness.get(&issue.id).map(|r| r.brief());
        let repo = item.repo.clone();
        let started = match self.better_window(|ws| ws.review_fit(&repo), cx) {
            // Where its harness runs: another window's server.
            Some(other) => other
                .update(cx, |ws, window, cx| {
                    ws.prepared = prepared;
                    let started = ws.work_on_with_agent(item, provider, model, Some(gap), window, cx);
                    ws.prepared = None;
                    started
                })
                .ok()
                .flatten(),
            None => {
                self.prepared = prepared;
                let started = self.work_on_with_agent(item, provider, model, Some(gap), window, cx);
                self.prepared = None;
                started
            }
        };
        match started {
            Some(launch) => RunState::Started { launch, at: now },
            None => RunState::Failed { reason: "It already has a session, or no harness covers its repo.".into(), at: now },
        }
    }

    /// Scouts scheduled issues that haven't been, two at a time, off the
    /// main thread, each in the harness that covers its repo.
    fn start_scouts(&mut self, sched: &mut crate::schedule::Schedule, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        for issue in crate::schedule::unscouted(sched) {
            if self.scouting.len() >= 2 {
                break;
            }
            // Where the session it prepares would run: a server's harness
            // open in another window first.
            let elsewhere = self.better_window(|ws| ws.review_fit(&issue.repo), cx).and_then(|w| w.read(cx).ok().and_then(|ws| ws.place_for(&issue.repo)));
            let Some((server, path)) = elsewhere.or_else(|| self.place_for(&issue.repo)) else { continue };
            let _ = &org;
            let (provider, model) = sched.scout_prefs(&issue.id);
            sched.readiness.insert(issue.id.clone(), crate::schedule::Readiness { state: "scouting".into(), ..Default::default() });
            self.scouting.insert(issue.id.clone());
            let id = issue.id.clone();
            cx.spawn(async move |this, cx| {
                let found = cx.background_executor().spawn(async move { crate::schedule::scout(&path, &issue, server.as_ref(), provider, model.as_deref()) }).await;
                let mut sched = crate::schedule::Schedule::load();
                sched.readiness.insert(id.clone(), found);
                sched.save();
                this.update(cx, |this, cx| {
                    this.scouting.remove(&id);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Kicks scouting off now, for what was just scheduled.
    fn scout_now(&mut self, cx: &mut Context<Self>) {
        let mut sched = crate::schedule::Schedule::load();
        let before = sched.clone();
        self.start_scouts(&mut sched, cx);
        if sched != before {
            sched.save();
        }
    }

    /// Marks started runs done once their work is: a PR merged, or open
    /// with its checks passing and no comments from others left open.
    fn check_scheduled_done(&mut self, cx: &mut Context<Self>) {
        use crate::schedule::{RunState, Schedule};
        let sched = Schedule::load();
        let started: Vec<String> = sched
            .starts
            .iter()
            .map(|s| &s.run)
            .chain(sched.sequences.iter().flat_map(|q| q.runs.iter()))
            .filter_map(|r| match r {
                RunState::Started { launch, .. } => Some(launch.clone()),
                _ => None,
            })
            .collect();
        if started.is_empty() {
            return;
        }
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .spawn(async move {
                    let Some(token) = crate::auth::token() else { return };
                    let viewer = crate::auth::saved_viewer().map(|v| v.login).unwrap_or_default();
                    let launches = crate::launch::saved();
                    let mut done = Vec::new();
                    for id in started {
                        let Some(launch) = launches.iter().find(|l| l.id == id) else { continue };
                        let urls = launch.pull_requests();
                        if urls.is_empty() {
                            continue;
                        }
                        let prs = crate::work_live::pull_requests(&token, &urls, &viewer);
                        let complete = prs.iter().any(|p| p.state == crate::work_panel::PrState::Merged)
                            || prs.iter().any(|p| p.state == crate::work_panel::PrState::Open && p.failed.is_empty() && p.pending.is_empty() && p.feedback.iter().all(|f| f.location.is_none()));
                        if complete {
                            done.push(id);
                        }
                    }
                    if done.is_empty() {
                        return;
                    }
                    let mut sched = Schedule::load();
                    let now = chrono::Utc::now();
                    // Done keeps when it started, so the next item's interval
                    // counts from there.
                    let _ = now;
                    let finish = |r: &mut RunState| {
                        if let RunState::Started { launch, at } = r {
                            if done.contains(launch) {
                                *r = RunState::Done { launch: launch.clone(), at: *at };
                            }
                        }
                    };
                    for s in &mut sched.starts {
                        finish(&mut s.run);
                    }
                    for q in &mut sched.sequences {
                        q.runs.iter_mut().for_each(finish);
                    }
                    sched.save();
                })
                .await;
        })
        .detach();
    }

    /// Starts one review of an open PR where you're a requested reviewer,
    /// none has been started, and its harness has an active review window,
    /// while fewer than `at_once` are running.
    /// Drives automatic follow-up revision rounds for unattended auto-post PR
    /// reviews (both open review tabs and closed launches whose PR updated)
    /// until approved, merged/closed, or the configured round cap is reached.
    fn process_auto_re_reviews(
        &mut self,
        settings: &crate::schedule::Settings,
        active_windows: &[crate::schedule::ReviewWindow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::review_panel::{load_auto_post_state, AutoReReviewAction};
        use crate::schedule::ReReviewTrigger;
        if settings.paused_all || settings.re_review_trigger == ReReviewTrigger::Off {
            return;
        }
        let counts = |sessions: &[Entity<SessionPage>], cx: &App| {
            sessions.iter().filter(|s| s.read(cx).is_active_unattended_review(cx)).count()
        };
        let own = window.window_handle();
        let other_windows: Vec<gpui::WindowHandle<Workspace>> = cx
            .windows()
            .into_iter()
            .filter(|h| *h != own)
            .filter_map(|h| h.downcast::<Workspace>())
            .collect();
        let others_running: usize = other_windows
            .iter()
            .filter_map(|h| h.read(cx).ok().map(|ws| counts(&ws.sessions, cx)))
            .sum();
        let mut running = counts(&self.sessions, cx) + others_running;
        if running >= settings.reviews_at_once {
            return;
        }

        // 1. Check open review tabs in this window first.
        let mut open_subject_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut local_reopen: Vec<(usize, crate::launch::Launch)> = Vec::new();
        let sessions = self.sessions.clone();
        for sess in &sessions {
            let (subject_id, review, launch, tab_idx) = {
                let s = sess.read(cx);
                let sid = s.launch.as_ref().and_then(|l| l.subject.as_ref().map(|sub| sub.id.clone()));
                let idx = self.tabs.iter().position(|t| t.nav == Nav::Session(s.id));
                (sid, s.review(), s.launch.clone(), idx)
            };
            if let Some(sid) = subject_id {
                open_subject_ids.insert(sid);
            }
            if running >= settings.reviews_at_once {
                continue;
            }
            let Some(review) = review else { continue };
            let (action, exited) = {
                let r = review.read(cx);
                let in_win = r
                    .harness_repo()
                    .as_deref()
                    .is_some_and(|h| crate::schedule::ReviewWindow::pick(active_windows, h).is_some());
                (r.auto_re_review_action(in_win, settings), r.is_live_exited())
            };
            let note = match action {
                AutoReReviewAction::Wait(secs) => Some(format!("Auto re-review in {secs}s")),
                AutoReReviewAction::MaxRoundsReached(n) => Some(format!("Auto re-review cap reached ({n} rounds)")),
                _ => None,
            };
            review.update(cx, |r, cx| r.set_auto_rereview_note(note, cx));
            if action == AutoReReviewAction::Trigger {
                if !exited {
                    if review.update(cx, |r, cx| r.trigger_auto_re_review(window, cx)) {
                        running += 1;
                    }
                } else if let (Some(idx), Some(launch)) = (tab_idx, launch) {
                    local_reopen.push((idx, launch));
                    running += 1;
                }
            }
        }
        // Resume any open-but-exited review tabs in place (from highest index down).
        local_reopen.sort_by_key(|(idx, _)| std::cmp::Reverse(*idx));
        for (idx, launch) in local_reopen {
            self.remove_tab(idx, cx);
            let folder = launch.harness_path.clone();
            let kind = Kind::from_provider(launch.provider);
            self.open_session_at(kind, folder, Some(launch), None, None, Some(idx), window, cx);
        }

        // 2. Collect open review subject IDs from other windows & trigger any ready live tabs there.
        let mut trigger_in_other: Vec<gpui::WindowHandle<Workspace>> = Vec::new();
        for other in &other_windows {
            if let Ok(ws) = other.read(cx) {
                for sess in &ws.sessions {
                    let s = sess.read(cx);
                    if let Some(sid) = s.launch.as_ref().and_then(|l| l.subject.as_ref().map(|sub| sub.id.clone())) {
                        open_subject_ids.insert(sid);
                    }
                    if running < settings.reviews_at_once {
                        if let Some(review) = s.review() {
                            let r = review.read(cx);
                            let in_win = r
                                .harness_repo()
                                .as_deref()
                                .is_some_and(|h| crate::schedule::ReviewWindow::pick(active_windows, h).is_some());
                            if r.auto_re_review_action(in_win, settings) == AutoReReviewAction::Trigger && !r.is_live_exited() {
                                trigger_in_other.push(*other);
                                running += 1;
                            }
                        }
                    }
                }
            }
        }
        if !trigger_in_other.is_empty() {
            let settings_copy = settings.clone();
            let active_copy = active_windows.to_vec();
            cx.defer(move |cx| {
                for other in trigger_in_other {
                    let _ = other.update(cx, |ws, win, cx| {
                        for sess in ws.sessions.clone() {
                            if let Some(review) = sess.read(cx).review() {
                                let in_win = review
                                    .read(cx)
                                    .harness_repo()
                                    .as_deref()
                                    .is_some_and(|h| crate::schedule::ReviewWindow::pick(&active_copy, h).is_some());
                                if review.read(cx).auto_re_review_action(in_win, &settings_copy) == AutoReReviewAction::Trigger {
                                    if review.update(cx, |r, cx| r.trigger_auto_re_review(win, cx)) {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
            });
        }

        if running >= settings.reviews_at_once {
            return;
        }

        // 3. Re-open a closed auto-post review launch whose PR has updated since
        //    its last non-approved round — run off the main thread so scanning
        //    saved launches and loading PR caches never stalls the UI.
        static REOPEN_SCAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if REOPEN_SCAN.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let fallback_viewer = crate::auth::saved_viewer().map(|v| v.login);
        let me = self.viewer.as_ref().map(|v| v.login.clone()).or(fallback_viewer);
        let settings_bg = settings.clone();
        let active_bg = active_windows.to_vec();
        let here = self.window_handle.and_then(|h| h.downcast::<Workspace>());
        cx.spawn(async move |this, cx| {
            let candidate = cx
                .background_executor()
                .spawn(async move {
                    let now = chrono::Utc::now();
                    let settle = chrono::Duration::seconds(settings_bg.re_review_settle_seconds as i64);
                    let mut prs_by_org: std::collections::HashMap<String, Option<std::sync::Arc<Vec<PrItem>>>> =
                        std::collections::HashMap::new();
                    let found = crate::launch::saved().into_iter().find(|launch| {
                        if launch.flow != crate::launch::Flow::Review {
                            return false;
                        }
                        let Some(subject) = launch.subject.as_ref() else { return false };
                        if open_subject_ids.contains(&subject.id) {
                            return false;
                        }
                        let dir = launch.dir();
                        if !dir.join("auto-post").exists() {
                            return false;
                        }
                        let state = load_auto_post_state(&dir);
                        if state.rounds == 0 || state.last_event.as_deref() == Some("APPROVE") {
                            return false;
                        }
                        if settings_bg.re_review_max_rounds > 0 && state.rounds >= settings_bg.re_review_max_rounds {
                            return false;
                        }
                        let in_win = crate::schedule::ReviewWindow::pick(&active_bg, &launch.harness_repo).is_some();
                        if !settings_bg.re_review_finish_outside_window && !in_win {
                            return false;
                        }
                        let prs = prs_by_org
                            .entry(launch.org.clone())
                            .or_insert_with(|| crate::prs::load_cached(&launch.org).ok());
                        let Some(prs) = prs.as_ref() else { return false };
                        let Some(pr) = prs.iter().find(|p| p.id == subject.id) else { return false };
                        if pr.state != PrState::Open || pr.draft {
                            return false;
                        }
                        match settings_bg.re_review_trigger {
                            ReReviewTrigger::OnNewCommits => {
                                let latest_commit = pr.last_commit_at.unwrap_or(pr.updated_at);
                                let newer = state.last_posted_at.is_some_and(|posted| latest_commit > posted);
                                newer && now.signed_duration_since(latest_commit) >= settle
                            }
                            ReReviewTrigger::OnReRequest => {
                                let requested = me
                                    .as_deref()
                                    .is_some_and(|m| pr.reviewers.iter().any(|r| r.requested && r.login.eq_ignore_ascii_case(m)));
                                requested && now.signed_duration_since(pr.updated_at) >= settle
                            }
                            ReReviewTrigger::Off => false,
                        }
                    });
                    REOPEN_SCAN.store(false, std::sync::atomic::Ordering::SeqCst);
                    found
                })
                .await;
            let Some(launch) = candidate else { return };
            let target = this
                .update(cx, |ws, cx| {
                    let repo = launch.subject.as_ref().map(|s| s.repo.as_str()).unwrap_or("");
                    ws.review_target(repo, cx).map(|(t, _)| t).flatten()
                })
                .ok()
                .flatten()
                .or(here);
            let Some(target) = target else { return };
            let _ = target.update(cx, |workspace, window, cx| {
                let folder = launch.harness_path.clone();
                let kind = Kind::from_provider(launch.provider);
                workspace.open_session(kind, folder, Some(launch), window, cx);
            });
        })
        .detach();
    }

    fn fill_review_window(&mut self, at_once: usize, gap: u32, windows: &[crate::schedule::ReviewWindow], window: &mut Window, cx: &mut Context<Self>) {
        // Check every org currently open across all windows (preferring server windows).
        let mut orgs: Vec<(String, String)> = Vec::new();
        let fallback_viewer = crate::auth::saved_viewer().map(|v| v.login);
        let mut push_org = |org: Option<&str>, viewer: Option<&str>| {
            let Some(org) = org else { return };
            let Some(me) = viewer.or(fallback_viewer.as_deref()) else { return };
            if !orgs.iter().any(|(o, _)| o.eq_ignore_ascii_case(org)) {
                orgs.push((org.to_string(), me.to_string()));
            }
        };
        for h in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
            if let Ok(ws) = h.read(cx) {
                if ws.on_server() {
                    push_org(ws.org.as_deref(), ws.viewer.as_ref().map(|v| v.login.as_str()));
                }
            }
        }
        push_org(self.org.as_deref(), self.viewer.as_ref().map(|v| v.login.as_str()));
        for h in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
            if let Ok(ws) = h.read(cx) {
                push_org(ws.org.as_deref(), ws.viewer.as_ref().map(|v| v.login.as_str()));
            }
        }
        if orgs.is_empty() {
            return;
        }
        // Running in any window: a review it starts may go to another.
        let counts = |sessions: &[Entity<SessionPage>], cx: &App| sessions.iter().filter(|s| s.read(cx).is_active_unattended_review(cx)).count();
        let own = window.window_handle();
        let others: usize = cx
            .windows()
            .into_iter()
            .filter(|h| *h != own)
            .filter_map(|h| h.downcast::<Workspace>())
            .filter_map(|h| h.read(cx).ok().map(|ws| counts(&ws.sessions, cx)))
            .sum();
        let running = counts(&self.sessions, cx) + others;
        if running >= at_once {
            return;
        }
        let reviewed: Vec<String> = crate::launch::saved().into_iter().filter(|l| l.flow == crate::launch::Flow::Review).filter_map(|l| l.subject.map(|s| s.id)).collect();
        let next = orgs.into_iter().find_map(|(org, me)| {
            let prs = crate::prs::load_cached(&org).ok()?;
            prs.iter().find_map(|p| {
                if p.state != PrState::Open || p.draft || reviewed.contains(&p.id) || !p.reviewers.iter().any(|r| r.requested && r.login.eq_ignore_ascii_case(&me)) {
                    return None;
                }
                let (target, harness) = self.review_target(&p.repo, cx)?;
                let win = crate::schedule::ReviewWindow::pick(windows, &harness)?;
                if !win.allows_pr(p.author_is_bot, p.author.as_deref()) {
                    return None;
                }
                Some((p.clone(), target, win.provider, win.model.clone(), win.id.clone()))
            })
        });
        // In the window that suits it (a server's, where its harness is
        // there), not this one's folder, which may be on this Mac.
        if let Some((pr, target, provider, model, win_id)) = next {
            let subject = crate::launch::Subject { id: pr.id, repo: pr.repo, number: pr.number, title: pr.title, url: pr.url };
            let here = self.window_handle.and_then(|h| h.downcast::<Workspace>());
            cx.defer(move |cx| {
                let Some(target) = target.or(here) else { return };
                let _ = target.update(cx, |workspace, window, cx| workspace.review_subject_with(subject, provider, model, Some(gap), Some(win_id), None, window, cx));
            });
        }
    }

    /// A recurring prompt, as an Ask started by the schedule. Whether it
    /// started.
    fn start_prompt(&mut self, prompt: &crate::schedule::Prompt, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(org) = self.org.clone() else { return false };
        let preferred = prompt.source_harness.as_deref().and_then(|sh| self.projects.iter().find(|p| p.id.eq_ignore_ascii_case(sh)).map(|p| p.id.clone()));
        let Some(harness) = preferred.or_else(|| self.project.clone()).or_else(|| self.projects.first().map(|p| p.id.clone())) else { return false };
        // In a window with the same harness on a server, when this one's
        // folder is on this Mac.
        let fit = |ws: &Workspace| (ws.org.as_deref() == Some(org.as_str()) && ws.projects.iter().any(|p| p.id.eq_ignore_ascii_case(&harness))).then(|| (true, ws.on_server()));
        if let Some(other) = self.better_window(fit, cx) {
            let prompt = prompt.clone();
            return other.update(cx, |ws, window, cx| ws.start_prompt_in(&prompt, &org, &harness, window, cx)).unwrap_or(false);
        }
        self.start_prompt_in(prompt, &org, &harness, window, cx)
    }

    /// A recurring prompt, started in this window's harness.
    fn start_prompt_in(&mut self, prompt: &crate::schedule::Prompt, org: &str, harness: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::launch::{self, Flow};
        let (org, harness) = (org.to_string(), harness.to_string());
        let mut launch = self.new_launch(Flow::Ask, prompt.name.clone(), &org, &harness, String::new(), None);
        if let Some(provider) = prompt.provider {
            launch.provider = provider;
        }
        launch.model = prompt.model.clone();
        launch.branch = format!("ask-{}-{}", chrono::Local::now().format("%Y-%m-%d"), launch.id[..8].to_lowercase());
        launch.unattended = Some(crate::schedule::Schedule::load().settings.gap_minutes);
        let mut brief = launch::ask_brief(&prompt.name, &harness, &launch.harness_path, &launch.branch);
        brief.push_str(crate::schedule::UNATTENDED);
        let write_context = |launch: &launch::Launch, org: &str, name: &str| {
            let context = launch.dir().join("context");
            let _ = std::fs::create_dir_all(&context);
            let _ = std::fs::write(context.join("README.md"), format!("# {org}\n\nStarted by the schedule: {name}.\n"));
        };
        let Some(source_path) = prompt.source_prompt.clone() else {
            let ask = launch::ask_prompt(&prompt.text, &launch.branch);
            write_context(&launch, &org, &prompt.name);
            self.start_launch(launch, &brief, &ask, false, window, cx);
            return true;
        };
        let source_repo = prompt.source_harness.clone().unwrap_or_else(|| harness.clone());
        let local_harness = launch.server.is_none().then(|| launch.harness_path.clone());
        let prompt_id = prompt.id.clone();
        let prompt_name = prompt.name.clone();
        let extra_text = prompt.text.clone();
        let branch = launch.branch.clone();
        let on_server = launch.server.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let resolved = cx
                .background_executor()
                .spawn({
                    let org = org.clone();
                    let source_repo = source_repo.clone();
                    let source_path = source_path.clone();
                    async move { crate::schedule::resolve_harness_prompt(&org, &source_repo, &source_path, local_harness.as_deref()) }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let message = match resolved {
                    Some(resolved) => crate::schedule::combine_prompt(&resolved.body, &resolved.skills, &extra_text, &prompt_name, &branch),
                    None if on_server => {
                        let fallback = format!("Read and follow the harness prompt at `{source_path}`.");
                        crate::schedule::combine_prompt(&fallback, &[], &extra_text, &prompt_name, &branch)
                    }
                    None => {
                        let mut fresh = crate::schedule::Schedule::load();
                        fresh.note(&prompt_id, &prompt_name, "failed", &format!("Couldn't read `{source_path}` from {source_repo}."));
                        fresh.save();
                        return;
                    }
                };
                let ask = launch::ask_prompt(&message, &branch);
                write_context(&launch, &org, &prompt_name);
                this.start_launch(launch, &brief, &ask, false, window, cx);
            })
            .ok();
        })
        .detach();
        true
    }

    /// Starts an interactive Ask session in the harness using a harness prompt
    /// document's body and any skills it names.
    fn start_from_prompt_doc(&mut self, doc: &crate::harness::Doc, provider: Option<crate::agent::Provider>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::launch::{self, Flow};
        let Some(org) = self.org.clone() else { return };
        let preferred = self.projects.iter().find(|p| p.id.eq_ignore_ascii_case(&doc.harness)).map(|p| p.id.clone());
        let Some(harness) = preferred.or_else(|| self.project.clone()).or_else(|| self.projects.first().map(|p| p.id.clone())) else {
            return Self::no_harness(window, cx);
        };
        let title = if doc.title.trim().is_empty() { launch::short_title(&doc.path) } else { doc.title.clone() };
        let mut launch = self.new_launch(Flow::Ask, title.clone(), &org, &harness, String::new(), None);
        if let Some(provider) = provider {
            launch.provider = provider;
        }
        launch.branch = format!("ask-{}-{}", chrono::Local::now().format("%Y-%m-%d"), launch.id[..8].to_lowercase());
        let brief = launch::ask_brief(&title, &harness, &launch.harness_path, &launch.branch);
        let message = doc.prompt_message(&launch.branch);
        let prompt = launch::ask_prompt(&message, &launch.branch);
        let context = launch.dir().join("context");
        let _ = std::fs::create_dir_all(&context);
        let _ = std::fs::write(
            context.join("README.md"),
            format!("# {org}\n\nStarted from the harness prompt `{}` ({title}).\n", doc.path),
        );
        self.start_launch(launch, &brief, &prompt, false, window, cx);
    }

    /// Spawns a live interactive Work session bound to a Factory Blueprint run.
    fn start_blueprint_session(
        &mut self,
        run_id: &str,
        title: &str,
        brief: &str,
        prompt: &str,
        harness_repo: Option<&str>,
        server: Option<crate::servers::Server>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::launch::Flow;
        let Some(org) = self.org.clone() else { return };
        let Some(harness) = harness_repo
            .map(str::to_string)
            .or_else(|| self.active_harness())
            .or_else(|| self.projects.first().map(|p| p.id.clone()))
        else {
            return Self::no_harness(window, cx);
        };
        let mut launch = self.new_launch(Flow::Work, title.to_string(), &org, &harness, String::new(), None);
        if server.is_some() {
            launch.server = server;
        }
        launch.branch = format!("bp-{}-{}", crate::launch::slug(title, 28), &launch.id[..6].to_lowercase());
        let launch_id = launch.id.clone();
        crate::blueprint_run::attach_session(run_id, launch_id);
        self.start_launch(launch, brief, prompt, false, window, cx);
        for page in self.pages() {
            if let Page::Blueprints(page) = page {
                page.update(cx, |page, cx| page.reload(cx));
            }
        }
    }

    /// Delivers loop-back review/verification findings directly into a blueprint's live session.
    fn send_to_blueprint_session(&mut self, launch_id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(session) = self
            .sessions
            .iter()
            .find(|s| s.read(cx).launch.as_ref().is_some_and(|l| l.id == launch_id))
            .cloned()
        {
            session.update(cx, |page, cx| page.tell(text, cx));
        }
    }

    /// Brings a blueprint's linked live session tab forward (or resumes it if closed).
    fn open_blueprint_session(&mut self, launch_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab_id) = self
            .sessions
            .iter()
            .find(|s| s.read(cx).launch.as_ref().is_some_and(|l| l.id == launch_id))
            .map(|s| s.read(cx).id)
        {
            self.show_session_tab(tab_id, window, cx);
            return;
        }
        if let Some(launch) = crate::launch::saved().into_iter().find(|l| l.id == launch_id) {
            self.resume_launch(launch, window, cx);
        }
    }

    /// Polls any blueprint runs waiting on PR/CI and checks auto-triggered blueprints.
    fn tick_blueprints(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        let harness = self.active_harness();
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
        let workdir = match &harness {
            Some(repo) => crate::launch::harness_path(&org, repo),
            None => std::env::current_dir().unwrap_or_else(|_| crate::paths::app_dir()),
        };
        let issues: Vec<crate::blueprint_run::TriggerIssue> = self
            .issues
            .read(cx)
            .open_issues()
            .into_iter()
            .map(|i| crate::blueprint_run::TriggerIssue { repo: i.repo, number: i.number, title: i.title, url: i.url, labels: i.labels })
            .collect();
        let work = self.work_lists().clone();
        cx.spawn(async move |this, cx| {
            let changed_ids: Vec<String> = cx
                .background_executor()
                .spawn(async move {
                    let mut ids = crate::blueprint_run::poll_pr_runs();
                    let started = crate::blueprint_run::evaluate_auto_triggers(&org, harness.as_deref(), &workdir, server.as_ref(), &issues, &work);
                    ids.extend(started.into_iter().map(|r| r.id));
                    ids
                })
                .await;
            if changed_ids.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                for run_id in &changed_ids {
                    if let Some((launch_id, text)) = crate::blueprint_run::take_pending_session_message(run_id) {
                        this.send_to_blueprint_session(&launch_id, &text, cx);
                    }
                }
                for page in this.pages() {
                    if let Page::Blueprints(page) = page {
                        page.update(cx, |page, cx| page.reload(cx));
                    }
                }
            });
        })
        .detach();
    }

    /// Map the System: claude writes the harness's architecture documents
    /// from the code, in this window's harness, and asks before opening a
    /// pull request with them.
    fn map_system(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::launch::{self, Flow};
        let (Some(org), Some(harness)) = (self.org.clone(), self.project.clone().or_else(|| self.projects.first().map(|p| p.id.clone()))) else { return };
        let mut launch = self.new_launch(Flow::Ask, "Map the System".to_string(), &org, &harness, String::new(), None);
        launch.branch = format!("map-system-{}-{}", chrono::Local::now().format("%Y-%m-%d"), launch.id[..4].to_lowercase());
        let brief = launch::map_brief(&org, &harness, &launch.harness_path, &launch.branch);
        let prompt = launch::map_prompt(&launch.branch);
        let context = launch.dir().join("context");
        let _ = std::fs::create_dir_all(&context);
        let _ = std::fs::write(context.join("README.md"), format!("# {org}\n\nMapping the system: the code is in the harness's projects/ clones.\n"));
        self.start_launch(launch, &brief, &prompt, false, window, cx);
    }

    /// Add to Schedule: the issues as a sequence from the next half hour,
    /// in the order picked; then the Schedule shows, to move it.
    fn schedule_issues(&mut self, issues: Vec<IssueItem>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::schedule::IssueRef;
        // An epic stands for its open sub-issues, in the order set on
        // GitHub; read off the main thread, then the sequence is made.
        let picked: Vec<(IssueRef, bool)> = issues.iter().map(|i| (IssueRef { id: i.id.clone(), repo: i.repo.clone(), number: i.number, title: i.title.clone(), url: i.url.clone() }, i.sub_issues > 0)).collect();
        let epic_name = (issues.len() == 1 && issues[0].sub_issues > 0).then(|| format!("#{} {}", issues[0].number, issues[0].title));
        cx.spawn_in(window, async move |this, cx| {
            let items: Vec<IssueRef> = cx
                .background_executor()
                .spawn(async move {
                    let token = crate::auth::token();
                    let mut items: Vec<IssueRef> = Vec::new();
                    for (issue, epic) in picked {
                        let subs = if epic { token.as_deref().and_then(|t| crate::schedule::sub_issues_in_order(t, &issue.id).ok()).unwrap_or_default() } else { Vec::new() };
                        let add = if subs.is_empty() { vec![issue] } else { subs };
                        for item in add {
                            if !items.iter().any(|x| x.id == item.id) {
                                items.push(item);
                            }
                        }
                    }
                    items
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                if items.is_empty() {
                    return;
                }
                // Then when: the sheet shows what's on, and where these land.
                let name = epic_name.clone().unwrap_or_else(|| if items.len() == 1 { items[0].label() } else { format!("{} issues", items.len()) });
                let harness = this.harness_for(&items[0].repo);
                let sheet = cx.new(|cx| crate::schedule_sheet::ScheduleSheet::new(name, items, harness, window, cx));
                let subscription = cx.subscribe_in(&sheet, window, |this, _, _: &crate::schedule_sheet::SheetEvent, window, cx| {
                    this.schedule_sheet = None;
                    // Scouting starts as soon as it's scheduled.
                    this.scout_now(cx);
                    this.focus_current(window, cx);
                    cx.notify();
                });
                this.schedule_sheet = Some((sheet, subscription));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run Now from the Schedule page: an issue start or a sequence's next
    /// item starts now, and a recurring prompt opens its Ask.
    fn run_now(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::schedule::{RunState, Schedule};
        let mut sched = Schedule::load();
        let gap = sched.settings.gap_minutes;
        let now = chrono::Utc::now();
        if let Some(i) = sched.starts.iter().position(|s| s.id == id) {
            let start = sched.starts[i].clone();
            // As the schedule starts it: where its harness runs.
            let run = self.start_scheduled(&start.issue, start.provider, start.model.clone(), gap, window, cx, now, &sched);
            sched.starts[i].run = run;
            sched.note(id, &start.issue.label(), "started", "Run Now");
        } else if let Some(i) = sched.sequences.iter().position(|q| q.id == id) {
            let mut seq = sched.sequences[i].clone();
            seq.runs.resize(seq.items.len(), RunState::Waiting);
            // Missed or failed items go again; else the next waiting one.
            if let Some(next) = seq.runs.iter().position(|r| matches!(r, RunState::Waiting | RunState::Missed { .. } | RunState::Failed { .. })) {
                let item = seq.items[next].clone();
                seq.runs[next] = self.start_scheduled(&item, seq.provider, seq.model.clone(), gap, window, cx, now, &sched);
                seq.paused = false;
                sched.note(id, &item.label(), "started", "Run Now");
            }
            sched.sequences[i] = seq;
        } else if let Some(p) = sched.prompts.iter().find(|p| p.id == id).cloned() {
            let started = self.start_prompt(&p, window, cx);
            sched.note(id, &p.name, if started { "started" } else { "failed" }, "Run Now");
        }
        sched.save();
    }

    /// Types a message into a session's terminal, by its launch.
    fn tell_session(&mut self, launch_id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(page) = self.sessions.iter().find(|p| p.read(cx).launch.as_ref().is_some_and(|l| l.id == launch_id)).cloned() {
            page.update(cx, |page, cx| page.tell(text, cx));
        }
    }

    /// New Plan, New Ask or New Quick Change; a plan can be for an issue.
    fn open_form(&mut self, flow: crate::launch::Flow, issue: Option<IssueItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form_with_provider(flow, issue, None, window, cx);
    }

    fn open_form_with_provider(&mut self, flow: crate::launch::Flow, issue: Option<IssueItem>, provider: Option<crate::agent::Provider>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::launch_form::{FormEvent, LaunchForm};
        if self.projects.is_empty() {
            return Self::no_harness(window, cx);
        }
        let projects = self.projects.clone();
        let form = cx.new(|cx| {
            let mut form = LaunchForm::new(flow, projects, issue, window, cx);
            if let Some(provider) = provider {
                form.set_provider(provider);
            }
            form
        });
        let subscription = cx.subscribe_in(&form, window, |this, _, event: &FormEvent, window, cx| {
            this.launch_form = None;
            if let FormEvent::Start(started) = event {
                this.start_from_form(started, window, cx);
            } else {
                this.focus_current(window, cx);
            }
            cx.notify();
        });
        self.launch_form = Some((form, subscription));
        cx.notify();
    }

    /// New Issue, from the Issues page, the + menu, or an issue's drawer
    /// as New Sub-issue (`parent`): a subpage over the current tab. A
    /// draft kept from before resumes rather than starting again.
    fn open_new_issue(&mut self, parent: Option<IssueItem>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::new_issue::{NewIssueEvent, NewIssueForm, Start};
        let Some(org) = self.org.clone() else { return };
        if self.viewer.is_none() {
            self.sync.error = Some("Sign in to GitHub to create issues.".into());
            return cx.notify();
        }
        let Some(tab) = self.tabs.get(self.active).map(|t| t.id) else { return };
        let back_title = self.tabs.get(self.active).map(|t| t.name.clone().unwrap_or_else(|| t.nav.title().to_string())).unwrap_or_default();
        if let Some(sub) = self.new_issue.as_mut() {
            sub.tab = tab;
            sub.showing = true;
            sub.form.update(cx, |form, cx| {
                form.set_back_title(back_title);
                if let Some(parent) = parent {
                    form.set_parent(parent, cx);
                }
                form.focus(window, cx);
            });
            return cx.notify();
        }
        let (repo, open_issues) = self.issues.read(cx).new_issue_start();
        let start = Start {
            repo: parent.as_ref().map(|p| p.repo.clone()).or(repo),
            parent,
            open_issues,
            board_number: self.workflow.project_number,
            viewer: self.viewer.as_ref().map(|v| v.login.clone()),
            projects: self.projects.clone(),
            back_title,
        };
        let form = cx.new(|cx| NewIssueForm::new(org, start, window, cx));
        let subscription = cx.subscribe_in(&form, window, |this, _, event: &NewIssueEvent, window, cx| {
            match event {
                NewIssueEvent::Back => {
                    if let Some(sub) = this.new_issue.as_mut() {
                        sub.showing = false;
                    }
                    this.focus_current(window, cx);
                }
                NewIssueEvent::Created(created) => {
                    this.new_issue = None;
                    this.show_created(created.clone(), cx);
                }
                NewIssueEvent::Cancel => {
                    this.new_issue = None;
                    this.focus_current(window, cx);
                }
            }
            cx.notify();
        });
        self.new_issue = Some(NewIssueSubpage { form, _subscription: subscription, tab, showing: true });
        cx.notify();
    }

    /// The New Issue subpage, when it's showing over the tab in view.
    fn new_issue_showing(&self) -> Option<Entity<crate::new_issue::NewIssueForm>> {
        let tab = self.tabs.get(self.active)?.id;
        self.new_issue.as_ref().filter(|s| s.showing && s.tab == tab).map(|s| s.form.clone())
    }

    /// Fetches a new issue into the store, then lists and opens it.
    fn show_created(&mut self, created: crate::new_issue::Created, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        cx.spawn(async move |this, cx| {
            let id = created.id.clone();
            let issue = cx
                .background_executor()
                .spawn(async move {
                    let token = auth::token()?;
                    crate::sync::refresh_item(&token, &org, &id).ok()?;
                    crate::issues::load_one(&org, &id)
                })
                .await;
            this.update(cx, |this, cx| {
                this.issues.update(cx, |page, cx| page.reload(cx));
                match issue {
                    Some(issue) => {
                        this.drawers.clear();
                        this.push_drawer(issue, cx);
                    }
                    None => cx.open_url(&created.url),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Review a Pull Request: pick one of the org's open PRs to review.
    fn open_pr_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::pr_picker::{PickerEvent, PrPicker};
        let Some(org) = self.org.clone() else { return };
        let me = self.viewer.as_ref().map(|v| v.login.clone());
        let picker = cx.new(|cx| PrPicker::new(org, me, window, cx));
        let subscription = cx.subscribe_in(&picker, window, |this, _, event: &PickerEvent, window, cx| {
            this.pr_picker = None;
            match event {
                PickerEvent::Pick(pr) => this.review_pr(pr.clone(), window, cx),
                PickerEvent::Cancel => this.focus_current(window, cx),
            }
            cx.notify();
        });
        self.pr_picker = Some((picker, subscription));
        cx.notify();
    }

    fn start_from_form(&mut self, started: &crate::launch_form::Started, window: &mut Window, cx: &mut Context<Self>) {
        use crate::launch::{self, Flow, Subject};
        let Some(org) = self.org.clone() else { return };
        let harness = started.harness.clone();
        match started.flow {
            Flow::Plan => {
                let topic = started.text.clone();
                let slug = launch::slug(&topic, 40);
                let branch = format!("plan-{}", if slug.is_empty() { "plan" } else { slug.as_str() });
                let subject = started.issue.as_ref().map(|i| Subject { id: i.id.clone(), repo: i.repo.clone(), number: i.number, title: i.title.clone(), url: i.url.clone() });
                let mut launch = self.new_launch(Flow::Plan, format!("Plan: {}", launch::short_title(&topic)), &org, &harness, branch.clone(), subject);
                launch.provider = started.provider;
                let mut brief = format!("# Planning: {topic}\n\n");
                let reference = started.issue.as_ref().map(|i| (format!("{}#{}", i.repo, i.number), i.number, i.repo.clone()));
                if let Some(issue) = &started.issue {
                    brief.push_str(&format!("Planning {}#{}: {}\n", issue.repo, issue.number, issue.title));
                }
                // The documents shared: copied beside the session, and into
                // its docs/ folder by the start script.
                let mut docs: Vec<crate::planning::Doc> = Vec::new();
                if !started.docs.is_empty() {
                    let folder = launch.dir().join("docs");
                    let _ = std::fs::create_dir_all(&folder);
                    for (path, commit) in &started.docs {
                        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
                        if std::fs::copy(path, folder.join(&name)).is_ok() {
                            docs.push(crate::planning::Doc { name, commit: *commit });
                        }
                    }
                    crate::planning::save_docs(&launch.dir(), &docs);
                    brief.push_str(&format!("\nShared with the room: {}\n", docs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")));
                }
                let mut prompt = launch::planning_prompt(&topic, &branch, reference.as_ref().map(|(r, n, repo)| (r.as_str(), *n, repo.as_str())), started.size, &docs);
                if !started.extra.is_empty() {
                    prompt.push_str("\n\n");
                    prompt.push_str(&started.extra);
                }
                self.start_launch(launch, &brief, &prompt, false, window, cx);
            }
            Flow::Ask => {
                let title = launch::short_title(&started.text);
                let mut launch = self.new_launch(Flow::Ask, format!("Ask: {title}"), &org, &harness, String::new(), None);
                launch.provider = started.provider;
                launch.branch = format!("ask-{}-{}", chrono::Local::now().format("%Y-%m-%d"), launch.id[..8].to_lowercase());
                let brief = launch::ask_brief(&title, &harness, &launch.harness_path, &launch.branch);
                let prompt = launch::ask_prompt(&started.text, &launch.branch);
                // What Gannin puts in context/: here, only what it holds.
                let context = launch.dir().join("context");
                let _ = std::fs::create_dir_all(&context);
                let _ = std::fs::write(
                    context.join("README.md"),
                    format!("# {org}\n\nGannin's org view isn't written here yet: use `gh` and the code for what the question needs.\n\nWritten {}.\n", chrono::Utc::now().to_rfc3339()),
                );
                self.start_launch(launch, &brief, &prompt, false, window, cx);
            }
            Flow::QuickChange => {
                let Some(repo) = started.repo.clone() else { return };
                let title = if started.extra.is_empty() { launch::short_title(&started.text) } else { started.extra.clone() };
                let mut launch = self.new_launch(Flow::QuickChange, format!("Quick change: {title}"), &org, &harness, String::new(), None);
                launch.provider = started.provider;
                let hex = launch.id[..4].to_lowercase();
                let slug = launch::slug(&title, 32);
                launch.branch = if slug.is_empty() { format!("quick-{hex}") } else { format!("quick-{slug}-{hex}") };
                let brief = format!(
                    "# Quick change in {repo}: {title}\n\n## A quick change\n\nStarted from a quick note in Gannin rather than a written-up issue, and there's no issue for it. It's meant to be small: a snag, a tweak or a one-line fix in {repo}. It needs no plan document. If it turns out bigger than that (more than one repo, a design decision to make, or more than a short piece of work), stop and say so before going further, so it can be written up as an issue.\n\n## The note\n\n{}\n\n{}",
                    started.text,
                    launch::working_here(&harness, &launch.harness_path, &launch.branch, None, &repo, true)
                );
                let prompt = launch::quick_change_prompt(&repo, &title, &launch.branch, false);
                self.start_launch(launch, &brief, &prompt, false, window, cx);
            }
            _ => {}
        }
    }

    /// Plan This: the New Plan form for the issue; or its planning session.
    fn plan_issue_as(&mut self, issue: IssueItem, provider: Option<crate::agent::Provider>, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_session(&issue.id, crate::launch::Flow::Plan, window, cx) {
            return;
        }
        self.open_form_with_provider(crate::launch::Flow::Plan, Some(issue), provider, window, cx);
    }

    /// Explain: Claude explains the PR in plain terms, as an Ask session
    /// about it, so the conversation can carry on.
    fn explain_pr(&mut self, pr: PrItem, window: &mut Window, cx: &mut Context<Self>) {
        let subject = crate::launch::Subject { id: pr.id.clone(), repo: pr.repo.clone(), number: pr.number, title: pr.title.clone(), url: pr.url.clone() };
        self.open_explain(subject, Vec::new(), window, cx);
    }

    /// Explain, as Gannin's: a conversation with claude about the PR in a
    /// sheet, without a terminal.
    fn open_explain(&mut self, subject: crate::launch::Subject, walkthrough: Vec<crate::review::Area>, window: &mut Window, cx: &mut Context<Self>) {
        let sheet = cx.new(|cx| crate::explain::ExplainSheet::new(subject, walkthrough, window, cx));
        let subscription = cx.subscribe_in(&sheet, window, |this, _, _: &crate::explain::CloseExplain, window, cx| {
            this.explain = None;
            this.focus_current(window, cx);
            cx.notify();
        });
        self.explain = Some((sheet, subscription));
        cx.notify();
    }

    /// The org's PR cache, read off the main thread.
    fn load_work(&mut self, org: String, cx: &mut Context<Self>) {
        self.sync.work_at = Some(std::time::Instant::now());
        cx.spawn(async move |this, cx| {
            let loaded = org.clone();
            let login = this.update(cx, |this, _| this.viewer.as_ref().map(|v| v.login.clone())).ok().flatten();
            // Live when signed in, else (or when GitHub can't answer) the cache.
            let work = cx
                .background_executor()
                .spawn(async move {
                    let live = login.is_some().then(auth::token).flatten().and_then(|token| work::load_live(&token).ok());
                    live.unwrap_or_else(|| work::load(&loaded, login))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.org.as_deref() == Some(org.as_str()) {
                    this.work = work;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // MARK: Sync

    /// Checks once a minute whether the org is due a sync: signed in, five
    /// minutes since the last, and GitHub's budget not low or refused.
    fn start_sync_loop(&mut self, cx: &mut Context<Self>) {
        self._sync_loop = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
            let Ok(()) = this.update(cx, |this, cx| {
                let every = chrono::Duration::minutes(this.sync.prefs.workload_minutes.max(1) as i64);
                let due = this.org.as_deref().is_some_and(|org| crate::sync::last_synced(org).is_none_or(|at| chrono::Utc::now() - at >= every));
                if due && !crate::github::should_hold_off() {
                    this.sync_now(None, false, cx);
                }
                // Your Work's live query, on its own interval.
                let work = this.sync.prefs.work_minutes;
                let work_due = work > 0 && this.sync.work_at.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(work as u64 * 60));
                if work_due && this.viewer.is_some() && !crate::github::should_hold_off() {
                    if let Some(org) = this.org.clone() {
                        this.load_work(org, cx);
                    }
                }
            }) else {
                return;
            };
        }));
    }

    /// Syncs an org (the current one by default) now, then has its pages
    /// read their caches again. `full` searches everything, not only what
    /// changed, as Gannin's Full Refresh.
    fn sync_now(&mut self, org: Option<String>, full: bool, cx: &mut Context<Self>) {
        if self.sync.running || self.viewer.is_none() {
            return;
        }
        let Some(org) = org.or_else(|| self.org.clone()) else { return };
        // Two windows on one org sync it once.
        if !SYNCING.lock().map(|mut s| s.insert(org.clone())).unwrap_or(false) {
            return;
        }
        let viewer = self.viewer.as_ref().map(|v| v.login.clone());
        self.sync.running = true;
        self.sync.error = None;
        self.sync.org = Some(org.clone());
        self.sync.progress = Default::default();
        let progress = self.sync.progress.clone();
        let options = crate::sync::Options {
            lookback_days: self.sync.prefs.lookback_days.unwrap_or_else(crate::sync::default_lookback_days),
            full_every: chrono::Duration::hours(self.sync.prefs.full_hours.max(1) as i64),
        };
        cx.notify();
        // The popover's steps tick off as they finish.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let Ok(running) = this.update(cx, |this, cx| {
                cx.notify();
                this.sync.running
            }) else {
                return;
            };
            if !running {
                return;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let synced_org = org.clone();
            let started = std::time::Instant::now();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let token = auth::token().ok_or(crate::github::Error::Unauthorised)?;
                    crate::sync::sync_org(&token, &synced_org, viewer.as_deref(), full, options, &progress)
                })
                .await;
            if let Ok(mut syncing) = SYNCING.lock() {
                syncing.remove(&org);
            }
            this.update(cx, |this, cx| {
                this.sync.running = false;
                let result = result.map_err(|e| e.to_string());
                match &result {
                    Ok(_) if this.org.as_deref() == Some(org.as_str()) => this.refresh_pages(cx),
                    Ok(_) => {}
                    Err(error) => this.sync.error = Some(error.clone()),
                }
                this.sync.runs.insert(0, SyncRun { org: org.clone(), at: chrono::Utc::now(), took: started.elapsed(), result });
                this.sync.runs.truncate(6);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// After a sync: every page re-reads the pilot's caches and harness state.
    fn refresh_pages(&mut self, cx: &mut Context<Self>) {
        self.load_harness_counts(cx);
        self.load_settings(cx);
        self.issues.update(cx, |page, cx| page.reload(cx));
        for page in self.pages() {
            match page {
                Page::Issues(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Prs(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Scorecard(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Activity(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Harness(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::HarnessFiles(page) => page.update(cx, |page, cx| page.reload(false, cx)),
                Page::WorkflowsPreview(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Blueprints(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::SchedulePreview(page) => page.update(cx, |page, cx| page.reload_harness_prompts(cx)),
                Page::AgentMetrics(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Releases(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Scans(page) => page.update(cx, |page, cx| page.reload(cx)),
                Page::Sbom(page) => page.update(cx, |page, cx| page.reload(cx)),
                _ => {}
            }
        }
        crate::notes::NotesStore::get(cx).update(cx, |store, cx| store.refresh_shared(cx));
        self.refresh_doc_drawers(cx);
        self.tick_blueprints(cx);
    }

    /// Re-reads any open harness document drawers from the latest snapshots.
    fn refresh_doc_drawers(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        let open: Vec<(usize, String, String)> = self
            .drawers
            .iter()
            .filter_map(|d| match &d.item {
                DrawerItem::Doc(doc) => Some((d.seq, doc.harness.clone(), doc.path.clone())),
                _ => None,
            })
            .collect();
        if open.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let updated: Vec<(usize, crate::harness::Doc)> = cx
                .background_executor()
                .spawn(async move {
                    open.into_iter()
                        .filter_map(|(seq, harness, path)| {
                            let snap = crate::harness_git::snapshot(&org, &harness)?;
                            let text = snap.file(&path)?;
                            let doc = crate::harness_doc::parse(&path, text, &snap.repo, &snap.branch)?;
                            Some((seq, doc))
                        })
                        .collect()
                })
                .await;
            this.update(cx, |this, cx| {
                let mut changed = false;
                for (seq, doc) in updated {
                    if let Some(drawer) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                        if let DrawerItem::Doc(existing) = &mut drawer.item {
                            if existing.text != doc.text || existing.branch != doc.branch {
                                *existing = doc;
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// "Synced 3m ago", "Syncing", or why it isn't, in the status bar; a
    /// click shows or hides the Sync panel (Sync Now is in it).
    fn sync_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let last = self.org.as_deref().and_then(crate::sync::last_synced);
        let label: String = if self.sync.running {
            let steps = self.sync.progress.lock().map(|s| (s.iter().filter(|s| s.done).count(), s.len())).unwrap_or_default();
            if steps.1 > 0 { format!("Syncing {} of {}", steps.0, steps.1) } else { "Syncing".into() }
        } else if let Some(until) = crate::github::paused_until() {
            format!("Paused to {}", until.with_timezone(&Local).format("%H:%M"))
        } else if self.sync.error.is_some() {
            "Sync failed".into()
        } else if let Some(at) = last {
            format!("Synced {}", crate::format::table_date(at))
        } else {
            "Sync".into()
        };
        let open = self.sync.open;
        // While it runs, a thin bar beneath the label fills as it goes.
        let fraction = self.sync_fraction();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("sync")
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if self.sync.error.is_some() { theme.critical() } else { theme.secondary })
                    .when(open, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Sync  ⌘4, ⌘R syncs now".into())).into())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.sync.open = !this.sync.open;
                        cx.notify();
                    }))
                    .child(label)
                    .when_some(fraction.filter(|_| self.sync.running), |d, f| {
                        d.child(div().mt_0p5().h(px(2.)).w_full().rounded_full().bg(theme.tile).child(div().h_full().w(relative(f)).rounded_full().bg(theme.selected)))
                    }),
            )
    }

    /// How far through the sync under way is, 0 to 1, by its steps.
    fn sync_fraction(&self) -> Option<f32> {
        let steps = self.sync.progress.lock().ok()?;
        (!steps.is_empty()).then(|| steps.iter().map(|s| s.fraction()).sum::<f32>() / steps.len() as f32)
    }

    /// The sync button: syncs now and shows the Sync panel. The background
    /// syncs and Command-R leave it as it is.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.sync.open = true;
        self.sync_now(None, false, cx);
        self.refresh_runs(cx);
        cx.notify();
    }

    /// Fetches the workflow runs for every CI tab now, whatever their age.
    fn refresh_runs(&mut self, cx: &mut Context<Self>) {
        for page in self.pages() {
            if let Page::Ci(page) = page {
                page.update(cx, |page, cx| page.sync_runs(true, cx));
            }
        }
    }

    /// Command-R (View › Refresh): syncs now in the background, the panel
    /// left as it is; the sync button's bar shows it going, and red if it fails.
    fn refresh_quietly(&mut self, cx: &mut Context<Self>) {
        self.sync_now(None, false, cx);
        self.refresh_runs(cx);
        cx.notify();
    }

    /// The Sync panel on the right, after Gannin's sync panel: the budget,
    /// the steps of the sync under way (or the last), each org and when it
    /// last synced, Refresh and Full Refresh, and the last few syncs.
    fn sync_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(320.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .bg(theme.sidebar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_1().text_color(theme.secondary).child("Sync"))
                    .child(
                        div()
                            .id("sync-now")
                            .mr_1()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .cursor_pointer()
                            .when(self.sync.running, |d| d.opacity(0.5))
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)))
                            .child(if self.sync.running { "Syncing" } else { "Sync Now" }),
                    )
                    .child(
                        div()
                            .id("close-sync")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(theme.tertiary)
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.sync.open = false;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(div().id("sync-body").flex_1().min_h_0().overflow_y_scroll().child(self.sync_body(theme, cx)))
    }

    /// Settings, as Gannin's Settings › Sync for what the pilot fetches.
    fn sync_settings(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = &self.sync.prefs;
        let quiet = |text: &str| div().text_xs().text_color(theme.secondary).child(text.to_string());
        let title = |text: &str| div().text_xs().font_weight(FontWeight::MEDIUM).child(text.to_string());
        let chip = |id: SharedString, label: String, on: bool| {
            div()
                .id(id)
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .text_color(if on { theme.fg } else { theme.secondary })
                .when(on, |d| d.bg(theme.row_selected))
                .hover(|s| s.bg(theme.row_selected))
                .child(label)
        };
        let minutes = |m: u32| if m >= 60 { format!("{}h", m / 60) } else { format!("{m}m") };
        let hours = |h: u32| if h >= 24 { format!("{}d", h / 24) } else { format!("{h}h") };
        let row = |children: Vec<gpui::AnyElement>| div().p_0p5().flex().flex_row().flex_wrap().gap_0p5().rounded_md().bg(theme.tile).children(children);
        let workload: Vec<gpui::AnyElement> = [2u32, 5, 10, 15, 30, 60]
            .into_iter()
            .map(|m| {
                chip(SharedString::from(format!("workload-{m}")), minutes(m), prefs.workload_minutes == m)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.sync.prefs.workload_minutes = m;
                        this.persist(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let full: Vec<gpui::AnyElement> = [6u32, 12, 24, 72, 168]
            .into_iter()
            .map(|h| {
                chip(SharedString::from(format!("full-{h}")), hours(h), prefs.full_hours == h)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.sync.prefs.full_hours = h;
                        this.persist(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let work: Vec<gpui::AnyElement> = [0u32, 1, 2, 5, 10, 15, 30, 60]
            .into_iter()
            .map(|m| {
                chip(SharedString::from(format!("work-{m}")), if m == 0 { "Off".into() } else { minutes(m) }, prefs.work_minutes == m)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.sync.prefs.work_minutes = m;
                        this.persist(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let reserve: Vec<gpui::AnyElement> = [250i64, 500, 1000, 1500, 2500]
            .into_iter()
            .map(|points| {
                chip(SharedString::from(format!("reserve-{points}")), format!("{points}"), prefs.reserve == points)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.sync.prefs.reserve = points;
                        crate::github::set_reserve(points);
                        this.persist(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let lookback = prefs.lookback_days.unwrap_or_else(crate::sync::default_lookback_days);
        let step = |id: &'static str, label: &'static str, by: i64| {
            chip(id.into(), label.into(), false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let now = this.sync.prefs.lookback_days.unwrap_or_else(crate::sync::default_lookback_days);
                this.sync.prefs.lookback_days = Some((now + by).clamp(1, 90));
                this.persist(cx);
                cx.notify();
            }))
        };
        // Each setting a group of its own, with a divider between them.
        let divider = || div().my_1().h(px(1.)).bg(theme.border);
        let group = || div().flex().flex_col().gap_1();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .pt_2()
            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.tertiary).child("Settings"))
            .child(group().child(title("Open PRs and issues, every")).child(row(workload)).child(quiet("What changed since the last fetch, and PRs merged in the lookback.")))
            .child(divider())
            .child(group().child(title("Everything searched again, every")).child(row(full)))
            .child(divider())
            .child(group().child(title("Your reviews and PRs, every")).child(row(work)).child(quiet("PRs your review is asked on, your own PRs and your issues, for Your Work.")))
            .child(divider())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(title(&format!("Merged work from the last {lookback} days")))
                    .child(div().flex_1())
                    .child(row(vec![step("lookback-less", "−", -1).into_any_element(), step("lookback-more", "+", 1).into_any_element()])),
            )
            .child(quiet("The lookback applies on the next refresh, which searches everything again."))
            .child(divider())
            .child(title("Keep in reserve (points)"))
            .child(row(reserve))
            .child(quiet("Automatic fetches wait for the reset once fewer are left, so what you open or Refresh still has budget."))
    }

    fn sync_body(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now();
        let quiet = |text: String| div().text_xs().text_color(theme.secondary).child(text);
        let heading = |text: &str| div().pt_2().pb_0p5().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.tertiary).child(text.to_string());
        let link = |id: SharedString, label: &str, enabled: bool| {
            div()
                .id(id)
                .text_xs()
                .text_color(if enabled { theme.selected } else { theme.tertiary })
                .when(enabled, |d| d.cursor_pointer())
                .child(label.to_string())
        };
        // GitHub's hourly budget: share left and the time to its reset.
        let budget = match (crate::github::rate_limit(), crate::github::paused_until()) {
            (_, Some(until)) => div().text_color(theme.critical()).text_xs().child(format!(
                "GitHub's rate limit is spent: syncing waits until {}",
                until.with_timezone(&Local).format("%H:%M")
            )),
            (Some(rate), None) => {
                let share = rate.remaining as f32 / rate.limit.max(1) as f32;
                let minutes = (rate.reset_at - now).num_minutes().max(0);
                let tint = if rate.is_low() { theme.critical() } else { theme.good() };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .child(quiet(format!("{:.0}% of GitHub's hourly budget left", share * 100.)))
                            .child(quiet(if minutes < 1 { "<1m to reset".into() } else { format!("{minutes}m to reset") })),
                    )
                    .child(div().h(px(4.)).w_full().rounded_full().bg(theme.tile).child(div().h_full().w(relative(share)).rounded_full().bg(tint)))
                    .child(quiet(format!("{} of {} points; automatic syncs hold off under {}", rate.remaining, rate.limit, crate::github::reserve())))
            }
            _ => quiet("GitHub's budget shows after the first sync.".into()),
        };
        let steps = self.sync.progress.lock().map(|s| s.clone()).unwrap_or_default();
        let current = self.sync.org.clone().or_else(|| self.org.clone()).unwrap_or_default();
        let run = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(heading(&if self.sync.running { format!("Syncing {current}") } else if steps.is_empty() { "Last sync".into() } else { format!("Last sync of {current}") }))
            .map(|d| {
                if steps.is_empty() {
                    d.child(quiet("Nothing synced yet this session.".into()))
                } else {
                    let running = self.sync.running;
                    let overall = self.sync_fraction().unwrap_or(0.);
                    d.when(running, |d| {
                        d.child(div().my_1().h(px(4.)).w_full().rounded_full().bg(theme.tile).child(div().h_full().w(relative(overall)).rounded_full().bg(theme.selected)))
                    })
                    .children(steps.into_iter().map(|step| {
                        let fraction = step.fraction();
                        let tally = match (step.done, step.count, step.total) {
                            (true, Some(n), _) => n.to_string(),
                            (false, _, Some(total)) => format!("{} of {total}", step.fetched),
                            _ => String::new(),
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(14.)).text_color(if step.done { theme.good() } else { theme.tertiary }).child(if step.done { "✓" } else { "•" }))
                                    .child(div().flex_1().text_xs().child(step.title))
                                    .child(quiet(tally)),
                            )
                            .when(running && !step.done && step.total.is_some(), |d| {
                                d.child(div().ml(px(22.)).h(px(3.)).rounded_full().bg(theme.tile).child(div().h_full().w(relative(fraction)).rounded_full().bg(theme.blue())))
                            })
                    }))
                }
            })
            .when_some(self.sync.error.clone(), |d, e| d.child(div().text_xs().text_color(theme.critical()).child(e)));
        let can_sync = !self.sync.running && self.viewer.is_some();
        let orgs = div().flex().flex_col().gap_0p5().child(heading("Orgs")).children(self.orgs.iter().enumerate().map(|(i, org)| {
            let last = crate::sync::last_synced(org);
            let synced = org.clone();
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_xs().when(self.org.as_deref() == Some(org.as_str()), |d| d.font_weight(FontWeight::SEMIBOLD)).child(org.clone()))
                .child(quiet(last.map(|at| format!("synced {}", crate::format::table_date(at))).unwrap_or_else(|| "not yet".into())))
                .child(link(SharedString::from(format!("sync-org-{i}")), "Sync", can_sync).when(can_sync, |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.sync_now(Some(synced.clone()), false, cx)))
                }))
        }));
        let log = (!self.sync.runs.is_empty()).then(|| {
            div().flex().flex_col().gap_0p5().child(heading("Recent")).children(self.sync.runs.iter().map(|run| {
                let what = match &run.result {
                    Ok(report) => format!(
                        "{} · {} PRs, {} issues",
                        if report.full { "full" } else { "changes" },
                        report.pull_requests,
                        report.issues
                    ),
                    Err(error) => error.clone(),
                };
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .text_xs()
                    .child(div().w(px(44.)).flex_none().text_color(theme.secondary).child(run.at.with_timezone(&Local).format("%H:%M").to_string()))
                    .child(div().flex_1().truncate().text_color(if run.result.is_err() { theme.critical() } else { theme.fg }).child(format!("{} · {what}", run.org)))
                    .child(div().text_color(theme.tertiary).child(format!("{:.1}s", run.took.as_secs_f32())))
            }))
        });
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child("Sync"))
                    .child(link("sync-refresh".into(), "Refresh", can_sync).when(can_sync, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sync_now(None, false, cx)))
                    }))
                    .child(link("sync-full".into(), "Full Refresh", can_sync).when(can_sync, |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sync_now(None, true, cx)))
                    })),
            )
            .child(budget)
            .child(run)
            .child(orgs)
            .children(log)
            .child(self.sync_settings(theme, cx))
            .child(quiet(
                "Synced into its own copy of the caches."
                    .into(),
            ))
    }

    // MARK: Account

    /// Who was signed in, from the pilot's own file and keychain item, then
    /// checked with GitHub (a rejected token signs out).
    fn load_viewer(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let saved = cx.background_executor().spawn(async { auth::saved_viewer() }).await;
            let had = saved.is_some();
            this.update(cx, |this, cx| this.set_viewer(saved, cx)).ok();
            if had {
                if let Some(checked) = cx.background_executor().spawn(async { auth::validate() }).await {
                    this.update(cx, |this, cx| this.set_viewer(checked, cx)).ok();
                }
            }
        })
        .detach();
    }

    fn set_viewer(&mut self, viewer: Option<Viewer>, cx: &mut Context<Self>) {
        if self.viewer != viewer {
            self.viewer = viewer;
            let me = self.viewer.as_ref().map(|v| v.login.clone());
            for page in self.pages() {
                match page {
                    Page::Prs(page) => page.update(cx, |page, cx| page.set_me(me.clone(), cx)),
                    Page::Scans(page) => page.update(cx, |page, _| page.set_me(me.clone())),
                    _ => {}
                }
            }
            // Your Work is read as whoever is signed in.
            if let Some(org) = self.org.clone() {
                self.load_work(org, cx);
            }
            cx.notify();
        }
    }

    /// GitHub's device flow: a code to enter on github.com, then a poll
    /// until it's authorised, as Gannin's sign-in.
    fn start_sign_in(&mut self, cx: &mut Context<Self>) {
        self.account_open = false;
        self.sign_in = Some(SignIn::Requesting);
        self.sign_in_task = Some(cx.spawn(async move |this, cx| {
            let fail = |message: String, this: &gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                this.update(cx, |this, cx| {
                    this.sign_in = Some(SignIn::Failed(message));
                    cx.notify();
                })
                .ok();
            };
            let code = match cx.background_executor().spawn(async { auth::request_code() }).await {
                Ok(code) => code,
                Err(message) => return fail(message, &this, cx),
            };
            let deadline = std::time::Instant::now() + code.expires_in();
            let mut interval = code.interval();
            let polled = code.clone();
            if this
                .update(cx, |this, cx| {
                    this.sign_in = Some(SignIn::Code { code, copied: false });
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            let token = loop {
                cx.background_executor().timer(interval).await;
                if std::time::Instant::now() > deadline {
                    return fail("The code expired before you authorised. Try again.".into(), &this, cx);
                }
                let code = polled.clone();
                match cx.background_executor().spawn(async move { auth::poll(&code, interval) }).await {
                    Poll::Token(token) => break token,
                    Poll::Wait(next) => interval = next,
                    Poll::Failed(message) => return fail(message, &this, cx),
                }
            };
            this.update(cx, |this, cx| {
                this.sign_in = Some(SignIn::Finishing);
                cx.notify();
            })
            .ok();
            match cx.background_executor().spawn(async move { auth::complete(&token) }).await {
                Ok(viewer) => {
                    this.update(cx, |this, cx| {
                        this.sign_in = None;
                        this.set_viewer(Some(viewer), cx);
                    })
                    .ok();
                }
                Err(message) => fail(message, &this, cx),
            }
        }));
        cx.notify();
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in = None;
        self.sign_in_task = None;
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.account_open = false;
        cx.background_executor().spawn(async { auth::sign_out() }).detach();
        self.set_viewer(None, cx);
    }

    /// At the right of the title bar, as Zed's: the avatar with a menu when
    /// signed in, else Sign In.
    fn account(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewer) = self.viewer.clone() else {
            return div()
                .id("sign-in")
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_sign_in(cx);
                }))
                .child("Sign In")
                .into_any_element();
        };
        let open = self.account_open;
        let item = |id: &'static str, label: &'static str| {
            div().id(id).mx_1().px_2().py_1().rounded_md().cursor_pointer().hover(|s| s.bg(theme.row_selected)).child(label)
        };
        let profile = format!("https://github.com/{}", viewer.login);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("account")
                    .p_0p5()
                    .rounded_full()
                    .cursor_pointer()
                    .when(open, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.account_open = !this.account_open;
                        cx.notify();
                    }))
                    .child(avatar(&viewer.login, viewer.avatar_url.as_deref(), 22., theme, cx)),
            )
            .when(open, |d| {
                d.child(
                    deferred(
                        anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                            div()
                                .id("account-menu")
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .mt_1()
                                .w(px(240.))
                                .py_1()
                                .flex()
                                .flex_col()
                                .bg(theme.popover)
                                .border_1()
                                .border_color(theme.border)
                                .rounded_lg()
                                .shadow_lg()
                                .child(
                                    div()
                                        .px_3()
                                        .py_1p5()
                                        .flex()
                                        .flex_col()
                                        .when_some(viewer.name.clone(), |d, name| d.child(div().font_weight(FontWeight::MEDIUM).child(name)))
                                        .child(div().text_xs().text_color(theme.secondary).child(format!("{} on GitHub", viewer.login))),
                                )
                                .child(div().my_1().h(px(1.)).bg(theme.border))
                                .child(item("account-profile", "Open Profile on GitHub").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.account_open = false;
                                    cx.open_url(&profile);
                                    cx.notify();
                                })))
                                .child(item("account-sign-out", "Sign Out").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sign_out(cx)))),
                        ),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }

    /// The device flow's sheet, over the window.
    fn sign_in_sheet(&self, step: &SignIn, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str, prominent: bool| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .map(|d| if prominent { d.bg(theme.selected).text_color(theme.on_selected) } else { d.border_1().border_color(theme.border) })
                .hover(|s| s.opacity(0.85))
                .child(label)
        };
        let cancel = button("sign-in-cancel", "Cancel", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_sign_in(cx)));
        let body = match step {
            SignIn::Requesting => div().text_color(theme.secondary).child("Asking GitHub for a code").into_any_element(),
            SignIn::Finishing => div().text_color(theme.secondary).child("Signing in").into_any_element(),
            SignIn::Failed(message) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_color(gpui::rgb(0xFF453A)).child(message.clone()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(button("sign-in-retry", "Try Again", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_sign_in(cx))))
                        .child(cancel),
                )
                .into_any_element(),
            SignIn::Code { code, copied } => {
                let user_code = code.user_code.clone();
                let uri = code.verification_uri.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_color(theme.secondary).child("Enter this code on GitHub:"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(theme.tile)
                                    .font_family("Menlo")
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(user_code.clone()),
                            )
                            .child(
                                button("sign-in-copy", if *copied { "Copied" } else { "Copy" }, false).on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(user_code.clone()));
                                        if let Some(SignIn::Code { copied, .. }) = this.sign_in.as_mut() {
                                            *copied = true;
                                        }
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(button("sign-in-open", "Open GitHub", true).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&uri))))
                            .child(cancel),
                    )
                    .child(div().text_xs().text_color(theme.secondary).child("Waiting for you to authorise"))
                    .into_any_element()
            }
        };
        div()
            .id("sign-in-scrim")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(gpui::black().opacity(0.35))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("sign-in-sheet")
                    .w(px(420.))
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_xl()
                    .shadow_lg()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Sign in with GitHub"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child("Signing out here leaves the Swift app signed in: each keeps its own sign-in."),
                    )
                    .child(body),
            )
    }

    /// Sessions whose process is still running.
    fn running(&self, cx: &App) -> Vec<Entity<SessionPage>> {
        self.sessions.iter().filter(|s| s.read(cx).state != State::Ended).cloned().collect()
    }

    /// What ending a session leaves behind, for the confirmations.
    fn ending_detail(pages: &[Entity<SessionPage>], cx: &App) -> String {
        let mut lines: Vec<String> = pages
            .iter()
            .map(|page| {
                let page = page.read(cx);
                format!("{} ({}) in {}", page.title(cx), page.state.label(), page.folder(cx).display())
            })
            .collect();
        let agent = pages.iter().any(|p| p.read(cx).kind.is_agent());
        lines.push(String::new());
        lines.push("Its process ends. Files it changed and commits it made stay where they are.".into());
        if agent {
            lines.push("To pick a session up again, run claude --continue (or agy --continue) in its folder.".into());
        }
        lines.join("\n")
    }

    /// Closing the last tab leaves an empty pane, as Zed's does; the window
    /// stays open. A session still running asks first, as ending the tab
    /// ends its process.
    /// What a pin is kept by: a session's saved key, so it's pinned again
    /// when it reopens; else the page.
    fn tab_key(&self, tab: &Tab, cx: &App) -> Option<String> {
        match tab.nav {
            Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).saved_key()),
            nav => serde_json::to_string(&nav).ok(),
        }
    }

    fn is_pinned(&self, tab: &Tab, cx: &App) -> bool {
        self.tab_key(tab, cx).is_some_and(|key| self.pinned.contains(&key))
    }

    fn toggle_pin(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(key) = self.tabs.get(index).and_then(|tab| self.tab_key(tab, cx)) else { return };
        if !self.pinned.remove(&key) {
            self.pinned.insert(key);
        }
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A pinned tab stays: unpin it first.
        if self.tabs.get(index).is_some_and(|tab| self.is_pinned(tab, cx)) {
            return;
        }
        let Some(nav) = self.tabs.get(index).map(|tab| tab.nav) else { return };
        if let Nav::Session(id) = nav {
            // Not while it's moving to a server: the move needs its folder
            // and the tab is replaced when it's done.
            if self.session(id, cx).is_some_and(|p| p.read(cx).moving.is_some()) {
                return;
            }
            if let Some(review) = self.session(id, cx).and_then(|p| p.read(cx).review()) {
                return self.close_review(id, review, window, cx);
            }
            if let Some(work) = self.session(id, cx).and_then(|p| p.read(cx).work()) {
                return self.close_work(id, work, window, cx);
            }
        }
        if let Nav::Session(id) = nav {
            if let Some(page) = self.session(id, cx).filter(|p| p.read(cx).state != State::Ended).cloned() {
                let title = page.read(cx).title(cx);
                let detail = Self::ending_detail(&[page], cx);
                let answer = window.prompt(
                    gpui::PromptLevel::Warning,
                    &format!("End \u{201c}{title}\u{201d}?"),
                    Some(&detail),
                    &["End Session", "Cancel"],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if answer.await == Ok(0) {
                        this.update(cx, |this, cx| {
                            if let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
                                this.remove_tab(index, cx);
                            }
                        })
                        .ok();
                    }
                })
                .detach();
                return;
            }
        }
        self.remove_tab(index, cx);
    }

    /// Closing a review's tab says what happens to it: one not posted
    /// offers Post Review first. Claude stops; the review, the person's
    /// dismissals and edits and the conversation stay in the session's
    /// folder, and opening the review from the PR again resumes it.
    fn close_review(&mut self, id: u32, review: Entity<crate::review_panel::ReviewPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let (has_result, posted, kept) = review.read(cx).closing();
        let title = self.session(id, cx).map(|p| p.read(cx).title(cx)).unwrap_or_default();
        let agent = self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref().map(|l| l.provider)).unwrap_or_default().name();
        let after = format!("{agent} stops. The review, your dismissals and edits stay, and opening the review from the pull request again picks it up where it was.");
        let (message, detail, buttons): (String, String, &[&str]) = if has_result && !posted {
            (
                format!("Close \u{201c}{title}\u{201d} without posting it?"),
                format!(
                    "{agent}'s review, with {}, hasn't been posted to GitHub.\n\n{after}",
                    match kept {
                        0 => "no findings kept".to_string(),
                        1 => "1 finding".to_string(),
                        n => format!("{n} findings"),
                    }
                ),
                &["Post Review", "Close Review", "Cancel"],
            )
        } else {
            (format!("Close \u{201c}{title}\u{201d}?"), after, &["Close Review", "Cancel"])
        };
        let answer = window.prompt(gpui::PromptLevel::Warning, &message, Some(&detail), buttons, cx);
        let offers_post = buttons.len() == 3;
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            this.update_in(cx, |this, window, cx| {
                let close = if offers_post { choice == Some(1) } else { choice == Some(0) };
                if offers_post && choice == Some(0) {
                    if let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
                        this.activate(index, window, cx);
                    }
                    review.update(cx, |review, cx| review.start_post(window, cx));
                } else if close {
                    // The record's last update, as Gannin's Finish makes it.
                    review.update(cx, |review, cx| review.record_on_close(cx));
                    if let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
                        this.remove_tab(index, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Closing a Work on This tab says what it leaves: claude stops, and
    /// the worktree with anything not committed or pushed stays, to pick up
    /// again from the issue. With every PR merged it offers Finish.
    fn close_work(&mut self, id: u32, work: Entity<crate::work_panel::WorkPanel>, window: &mut Window, cx: &mut Context<Self>) {
        let (notes, merged) = work.read(cx).closing();
        let title = self.session(id, cx).map(|p| p.read(cx).title(cx)).unwrap_or_default();
        let agent = self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref().map(|l| l.provider)).unwrap_or_default().name();
        let mut detail = String::new();
        if !notes.is_empty() {
            detail.push_str(&notes.join("\n"));
            detail.push_str("\n\n");
        }
        detail.push_str(&format!("{agent} stops. The worktree and its changes stay, and Work on This on the issue picks the session up again."));
        let buttons: &[&str] = if merged { &["Finish and Remove Worktrees", "Close", "Cancel"] } else { &["Close", "Cancel"] };
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Close \u{201c}{title}\u{201d}?"), Some(&detail), buttons, cx);
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            this.update_in(cx, |this, window, cx| {
                let close = if merged { choice == Some(1) } else { choice == Some(0) };
                if merged && choice == Some(0) {
                    work.update(cx, |work, cx| work.start_finish(window, cx));
                } else if close {
                    if let Some(index) = this.tabs.iter().position(|t| t.nav == Nav::Session(id)) {
                        this.remove_tab(index, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// New Window: another window, which opens a folder of its own (Open
    /// Recent); it opens again after a relaunch until it's closed.
    fn new_window(&mut self, cx: &mut Context<Self>) {
        let open: Vec<usize> = cx.windows().into_iter().filter_map(|h| h.downcast::<Workspace>()).filter_map(|h| h.read(cx).ok().map(|w| w.slot)).chain(std::iter::once(self.slot)).collect();
        let slot = open.iter().chain(crate::state::extra_slots().iter()).max().copied().unwrap_or(0) + 1;
        let saved = SavedState { org: self.org.clone(), ..SavedState::default() };
        let options = window_options(cx);
        let opened = cx.open_window(options, move |window, cx| cx.new(|cx| Workspace::new(saved, slot, window, cx)));
        // A new window opens a folder of its own, as Zed's does.
        if let Ok(handle) = opened {
            handle.update(cx, |workspace, window, cx| workspace.open_switcher(Pick::Folder, window, cx)).ok();
        }
    }

    /// Opens the windows besides the first that were open when it quit.
    pub fn reopen_windows(cx: &mut App) {
        for slot in crate::state::extra_slots() {
            let saved = SavedState::load_slot(slot);
            let options = window_options_for(saved.window.clone(), cx);
            let _ = cx.open_window(options, move |window, cx| cx.new(|cx| Workspace::new(saved, slot, window, cx)));
        }
    }

    /// Quitting with sessions running asks first, as Gannin's quit guard does.
    /// Whether the window can close now: at once when nothing's running in
    /// it, else after asking, closing it if the person says so.
    /// `this` is marked closed before its state goes, when it closes after
    /// asking; when it can close at once the caller marks it.
    fn confirm_close(running: Vec<Entity<SessionPage>>, slot: usize, this: gpui::WeakEntity<Self>, window: &mut Window, cx: &mut App) -> bool {
        // The last window's state stays: closing it quits, and it should
        // come back at the next launch, as quitting brings every window back.
        let own = window.window_handle();
        let others = cx.windows().into_iter().any(|h| h != own && h.downcast::<Workspace>().is_some());
        let forget = move || {
            // A test copy's windows have no state of their own to forget.
            if others && !crate::state::beside() {
                remove_slot(slot);
            }
        };
        if running.is_empty() {
            forget();
            return true;
        }
        let message = match running.len() {
            1 => "Close this window and end the session that's running in it?".to_string(),
            n => format!("Close this window and end the {n} sessions running in it?"),
        };
        let detail = Self::ending_detail(&running, cx);
        let answer = window.prompt(gpui::PromptLevel::Warning, &message, Some(&detail), &["Close Window", "Cancel"], cx);
        window
            .spawn(cx, async move |cx| {
                if answer.await == Ok(0) {
                    this.update(cx, |workspace, _| workspace.closed = true).ok();
                    forget();
                    cx.update(|window, _| window.remove_window()).ok();
                }
            })
            .detach();
        false
    }

    /// Close Window: as the window's close button, asking first while
    /// sessions run in it.
    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Self::confirm_close(self.running(cx), self.slot, cx.entity().downgrade(), window, cx) {
            self.closed = true;
            window.remove_window();
        }
    }

    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Every window's sessions end with the app.
        let mut running = self.running(cx);
        let own = window.window_handle();
        for handle in cx.windows() {
            if handle == own {
                continue;
            }
            if let Some(other) = handle.downcast::<Workspace>() {
                if let Ok(workspace) = other.read(cx) {
                    running.extend(workspace.running(cx));
                }
            }
        }
        if running.is_empty() {
            return cx.quit();
        }
        let message = match running.len() {
            1 => "Quit and end the session that's running?".to_string(),
            n => format!("Quit and end the {n} sessions that are running?"),
        };
        let detail = Self::ending_detail(&running, cx);
        let answer = window.prompt(gpui::PromptLevel::Warning, &message, Some(&detail), &["Quit", "Cancel"], cx);
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    }

    fn remove_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        // Dropping a session's terminal ends its process (a hangup).
        if let Nav::Session(id) = self.tabs.remove(index).nav {
            // Its mirror stops with it, if it ran on a server.
            if let Some(launch) = self.sessions.iter().find(|s| s.read(cx).id == id).and_then(|s| s.read(cx).launch.clone()) {
                crate::servers::unwatch(&launch.id);
            }
            self.sessions.retain(|s| s.read(cx).id != id);
            self.sync_reviewing(cx);
        }
        if self.active >= self.tabs.len() || self.active > index {
            self.active = self.active.saturating_sub(1);
        }
        cx.notify();
    }

    fn current(&self) -> Option<Nav> {
        self.tabs.get(self.active).map(|tab| tab.nav)
    }

    fn push_drawer(&mut self, issue: IssueItem, cx: &mut Context<Self>) {
        let store = self.issues.read(cx);
        let parent = issue.parent_id.as_deref().and_then(|id| store.issue(id));
        let sub_issues = store.sub_issues(&issue.id);
        let id = issue.id.clone();
        self.open_drawer(DrawerItem::Issue(IssueDrawer { issue, parent, sub_issues }), id, cx);
    }

    /// Opens an issue or PR from a link in its drawer, never on GitHub when
    /// it can be helped: the stored issue or PR when there is one, else a
    /// stub the drawer fills from GitHub. With no node ID, or not knowing
    /// which it is, GitHub is asked first; only if that fails does it open
    /// in the browser.
    fn open_item(&mut self, link: ItemLink, cx: &mut Context<Self>) {
        if link.pull != Some(true) {
            let store = self.issues.read(cx);
            let found = link.id.as_deref().and_then(|id| store.issue(id)).or_else(|| store.issue_by_number(&link.repo, link.number));
            if let Some(issue) = found {
                self.push_drawer(issue, cx);
                return;
            }
        }
        let org = self.org.clone();
        cx.spawn(async move |this, cx| {
            let (link, pr) = cx
                .background_executor()
                .spawn(async move {
                    let mut link = link;
                    if link.id.is_none() || link.pull.is_none() {
                        if let Some((id, pull, title)) = auth::token().and_then(|token| lookup_item(&token, &link.repo, link.number)) {
                            link.id = Some(id);
                            link.pull = Some(pull);
                            if link.title.is_empty() {
                                link.title = title;
                            }
                        }
                    }
                    // A PR from the cache, so its drawer has its state and checks.
                    let pr = match (&org, link.pull) {
                        (Some(org), Some(true)) => crate::prs::load(org)
                            .ok()
                            .and_then(|prs| prs.into_iter().find(|p| link.id.as_deref() == Some(p.id.as_str()) || (p.number == link.number && p.repo.eq_ignore_ascii_case(&link.repo)))),
                        _ => None,
                    };
                    (link, pr)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(id) = link.id.clone() else {
                    cx.open_url(&link.url);
                    return;
                };
                if link.pull == Some(true) {
                    this.push_pr_drawer(pr.unwrap_or_else(|| PrItem::stub(&id, &link.repo, link.number, &link.title, &link.url)), cx);
                } else {
                    let found = this.issues.read(cx).issue(&id);
                    this.push_drawer(found.unwrap_or_else(|| IssueItem::stub(&id, &link.repo, link.number, &link.title, &link.url, link.open)), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn push_pr_drawer(&mut self, pr: PrItem, cx: &mut Context<Self>) {
        let id = pr.id.clone();
        self.open_drawer(DrawerItem::Pull(pr), id, cx);
    }

    fn open_drawer(&mut self, item: DrawerItem, id: String, cx: &mut Context<Self>) {
        self.drawer_seq += 1;
        let seq = self.drawer_seq;
        let is_issue = matches!(item, DrawerItem::Issue(_));
        let on_github = !matches!(item, DrawerItem::Doc(_));
        let related = match &item {
            DrawerItem::Pull(pr) => self.org.clone().map(|org| {
                let (repo, number, url) = (pr.repo.clone(), pr.number, pr.url.clone());
                let key = crate::issues::related_key(&repo, number);
                let page = cx.new(|cx| crate::pull_page::PullPage::related_only(pr.clone(), org, cx));
                let sessions = self.related_sessions(cx).remove(&key).unwrap_or_default();
                let local = self.issues.read(cx).about_pull(&repo, number, &url);
                page.update(cx, |p, cx| {
                    p.set_related(sessions, cx);
                    p.set_local(local, cx);
                });
                // Each opens on top, as the PR page's Related does.
                self._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::pull_page::OpenLinked, cx| this.open_item(ItemLink::linked(event), cx)));
                self._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::pull_page::OpenPull, cx| this.open_item(ItemLink::pull(&event.0), cx)));
                self._subscriptions.push(cx.subscribe(&page, |this, _, event: &crate::harness::OpenDoc, cx| {
                    let id = event.0.path.clone();
                    this.open_drawer(DrawerItem::Doc(event.0.clone()), id, cx);
                }));
                page
            }),
            _ => None,
        };
        self.drawers.push(Drawer { seq, item, work_menu_open: false, text: None, related });
        // What's cached shows at once, off the main thread; then, signed in,
        // the item is fetched from GitHub and the drawer (and for an issue,
        // the list) shows it as it is now.
        let org = self.org.clone();
        let live = on_github && self.viewer.is_some() && !crate::github::should_hold_off();
        cx.spawn(async move |this, cx| {
            let cached_id = id.clone();
            let cached_org = org.clone().unwrap_or_default();
            let text = cx.background_executor().spawn(async move { detail::load_text(&cached_org, &cached_id).map(Arc::new) }).await;
            let shown = this
                .update(cx, |this, cx| {
                    let Some(drawer) = this.drawers.iter_mut().find(|d| d.seq == seq) else { return false };
                    drawer.text = Some(text);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            let Some(org) = org.filter(|_| live && shown) else { return };
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let token = auth::token()?;
                    let text = crate::sync::refresh_item(&token, &org, &id).ok()?;
                    let issue = if is_issue { crate::issues::load_one(&org, &id) } else { None };
                    Some((text, issue))
                })
                .await;
            let Some((text, issue)) = fetched else { return };
            this.update(cx, |this, cx| {
                if let Some(drawer) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                    if let Some(text) = text {
                        drawer.text = Some(Some(Arc::new(text)));
                    }
                    if let (Some(fresh), DrawerItem::Issue(item)) = (issue.clone(), &mut drawer.item) {
                        item.issue = fresh;
                    }
                }
                if issue.is_some() {
                    this.issues.update(cx, |page, cx| page.reload(cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn pop_drawer(&mut self, cx: &mut Context<Self>) {
        if self.drawers.pop().is_some() {
            cx.notify();
        }
    }

    /// The drawers over the page: the scrim, then each drawer, those
    /// beneath the top one peeking out to its left.
    fn drawer_stack(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.drawers.len();
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                div()
                    .id("drawer-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(black().opacity(if theme.dark { 0.35 } else { 0.18 }))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| this.pop_drawer(cx))),
            )
            .children(self.drawers.iter().enumerate().filter(|(i, _)| count - 1 - i <= 3).map(|(index, drawer)| {
                let depth = count - 1 - index;
                let offset = depth as f32 * DRAWER_PEEK;
                let on_top = depth == 0;
                div()
                    .id(("drawer", drawer.seq))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(offset))
                    .w(px(DRAWER_WIDTH))
                    .max_w(relative(0.96))
                    .flex()
                    .flex_col()
                    .bg(theme.bg)
                    .border_l_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .occlude()
                    // A drawer beneath the top one goes back to it.
                    .when(!on_top, |d| {
                        d.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                this.drawers.truncate(index + 1);
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                    })
                    .child(self.drawer_header(drawer, count, theme, cx))
                    .child(
                        div()
                            .id(("drawer-body", drawer.seq))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .when(!on_top, |d| d.opacity(0.6))
                            .child(match &drawer.item {
                                DrawerItem::Issue(item) => self.issue_page(drawer, item, theme, cx).into_any_element(),
                                DrawerItem::Pull(pr) => self.pr_page(drawer, pr, theme, cx).into_any_element(),
                                DrawerItem::Doc(doc) => self.doc_page(drawer, doc, theme, cx).into_any_element(),
                            }),
                    )
                    .with_animation(
                        ("drawer-slide", drawer.seq),
                        Animation::new(std::time::Duration::from_millis(240)).with_easing(ease_out_quint()),
                        move |drawer, delta| drawer.right(px(offset - (DRAWER_WIDTH + 24.) * (1.0 - delta))),
                    )
            }))
    }

    fn drawer_header(&self, drawer: &Drawer, count: usize, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id((id, drawer.seq))
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .text_color(theme.secondary)
                .hover(|s| s.bg(theme.row_selected))
                .child(label)
        };
        div()
            .h(px(36.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .text_color(theme.secondary)
                    .child({
                        let kind = match &drawer.item {
                            DrawerItem::Issue(_) => "Issue",
                            DrawerItem::Pull(_) => "Pull Request",
                            DrawerItem::Doc(doc) => doc.kind.title(),
                        };
                        if count > 1 {
                            format!("{kind} · {} of {count}", self.drawers.iter().position(|d| d.seq == drawer.seq).unwrap_or(0) + 1)
                        } else {
                            kind.into()
                        }
                    }),
            )
            .children(self.drawer_actions(drawer, theme, cx))
            .child(button("close-drawer", "×").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pop_drawer(cx))))
    }

    /// The drawer bar's buttons, as `IssueSheet`'s and the PR drawer's:
    /// Open on GitHub, then what Claude can do with it.
    fn drawer_actions(&self, drawer: &Drawer, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use crate::launch::Flow;
        let seq = drawer.seq;
        // A button with its icon on the left; `lead` is the drawer's main
        // one, filled blue.
        let button = |id: &'static str, icon: &'static str, label: String, tip: String, lead: bool| {
            div()
                .id((id, seq))
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .map(|d| if lead { d.bg(theme.selected).text_color(theme.on_selected).hover(|s| s.opacity(0.85)) } else { d.border_1().border_color(theme.border).hover(|s| s.bg(theme.row_selected)) })
                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                .child(gpui::svg().path(icon).size(px(14.)).flex_none().text_color(if lead { theme.on_selected } else { theme.fg }))
                .child(label)
        };
        let action = |id: &'static str, icon: &'static str, label: String, tip: String| button(id, icon, label, tip, false);
        let github = |id: &'static str, tip: String| button(id, "icons/github.svg", "Open on GitHub".into(), tip, false);
        let mut actions: Vec<AnyElement> = Vec::new();
        match &drawer.item {
            DrawerItem::Issue(item) => {
                let issue = item.issue.clone();
                let url = issue.url.clone();
                actions.push(
                    github("issue-github", "Open this issue on GitHub".into())
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                        .into_any_element(),
                );
                let has_session = self.session_for(&issue.id, Flow::Work, cx).is_some() || Self::saved_launch(&issue.id, Flow::Work).is_some();
                let has_plan = self.session_for(&issue.id, Flow::Plan, cx).is_some() || Self::saved_launch(&issue.id, Flow::Plan).is_some();
                let harness = self.harness_for(&issue.repo).unwrap_or_default();
                let default = crate::agent::default_provider();
                let other = default.other();
                let menu_open = drawer.work_menu_open;
                let parent = issue.clone();
                actions.push(
                    action("new-sub-issue", "icons/square_plus.svg", "New Sub-issue".into(), "Create an issue under this one, drafted with the default agent".into())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_new_issue(Some(parent.clone()), window, cx)))
                        .into_any_element(),
                );
                let planned = issue.clone();
                actions.push(
                    if has_plan {
                        action("plan-this", "icons/list_todo.svg", "Open Planning".into(), "Show this issue's planning session".into())
                    } else {
                        action("plan-this", "icons/list_todo.svg", "Plan This".into(), "Plan this issue with the team: requirements, design and tasks, then its sub-issues".into())
                    }
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.plan_issue_as(planned.clone(), None, window, cx)))
                    .into_any_element(),
                );
                let bp_issue = issue.clone();
                actions.push(
                    action("issue-run-blueprint", "icons/git_graph.svg", "Run Blueprint".into(), "Run a Factory Blueprint on this issue".into())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.drawers.clear();
                            this.navigate(Nav::Blueprints, false, window, cx);
                            for page in this.pages() {
                                if let Page::Blueprints(page) = page {
                                    page.update(cx, |page, cx| page.start_issue_run(&bp_issue, cx));
                                }
                            }
                        }))
                        .into_any_element(),
                );
                if has_session {
                    actions.push(
                        action("work-on-this", "icons/sparkle.svg", "Open Session".into(), format!("Show this issue's session, in {harness}"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.work_on_as(issue.clone(), None, window, cx)))
                            .into_any_element(),
                    );
                } else {
                    let issue_other = issue.clone();
                    let tip = format!("Work on this issue with {}, in {harness}", default.label());
                    actions.push(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .items_center()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .id(("work-on-this", seq))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2()
                                    .py_0p5()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.row_selected))
                                    .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                            d.work_menu_open = false;
                                        }
                                        this.work_on_as(issue.clone(), Some(default), window, cx);
                                    }))
                                    .child(gpui::svg().path("icons/sparkle.svg").size(px(14.)).flex_none().text_color(theme.fg))
                                    .child("Work on This"),
                            )
                            .child(
                                div()
                                    .id(("work-on-this-more", seq))
                                    .px_1p5()
                                    .py_0p5()
                                    .border_l_1()
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.row_selected))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                            d.work_menu_open = !d.work_menu_open;
                                        }
                                        cx.notify();
                                    }))
                                    .child("▾"),
                            )
                            .when(menu_open, |d| {
                                d.child(
                                    deferred(
                                        anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                                            div()
                                                .id(("work-on-this-menu", seq))
                                                .occlude()
                                                .on_mouse_down_out(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                                    if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                                        d.work_menu_open = false;
                                                    }
                                                    cx.notify();
                                                }))
                                                .mt(px(28.))
                                                .py_1()
                                                .min_w(px(195.))
                                                .bg(theme.popover)
                                                .border_1()
                                                .border_color(theme.border)
                                                .rounded_lg()
                                                .shadow_lg()
                                                .text_sm()
                                                .text_color(theme.fg)
                                                .child(
                                                    div()
                                                        .id(("work-on-this-other", seq))
                                                        .mx_1()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(theme.row_selected))
                                                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                                            if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                                                d.work_menu_open = false;
                                                            }
                                                            this.work_on_as(issue_other.clone(), Some(other), window, cx);
                                                        }))
                                                        .child(format!("Work with {}", other.label())),
                                                ),
                                        ),
                                    )
                                    .with_priority(2),
                                )
                            })
                            .into_any_element(),
                    );
                }
            }
            DrawerItem::Doc(doc) => {
                let url = doc.url();
                actions.push(
                    github("doc-github", "Open this document in the harness on GitHub".into())
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                        .into_any_element(),
                );
                if doc.kind == crate::harness::HarnessKind::Prompts {
                    let default = crate::agent::default_provider();
                    let other = default.other();
                    let menu_open = drawer.work_menu_open;
                    let doc_default = doc.clone();
                    let doc_other = doc.clone();
                    let harness = self
                        .projects
                        .iter()
                        .find(|p| p.id.eq_ignore_ascii_case(&doc.harness))
                        .map(|p| p.id.clone())
                        .or_else(|| self.project.clone())
                        .or_else(|| self.projects.first().map(|p| p.id.clone()));
                    let tip = match harness {
                        Some(harness) => format!("Start a {} session using this prompt, in {harness}", default.label()),
                        None => format!("Start a {} session using this prompt", default.label()),
                    };
                    actions.push(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .items_center()
                            .rounded_md()
                            .bg(theme.selected)
                            .text_color(theme.on_selected)
                            .child(
                                div()
                                    .id(("prompt-start-session", seq))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_l_md()
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.85))
                                    .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                            d.work_menu_open = false;
                                        }
                                        this.start_from_prompt_doc(&doc_default, Some(default), window, cx);
                                    }))
                                    .child(gpui::svg().path("icons/sparkle.svg").size(px(14.)).flex_none().text_color(theme.on_selected))
                                    .child("Start Session"),
                            )
                            .child(
                                div()
                                    .id(("prompt-start-session-more", seq))
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_r_md()
                                    .border_l_1()
                                    .border_color(theme.on_selected.opacity(0.25))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                            d.work_menu_open = !d.work_menu_open;
                                        }
                                        cx.notify();
                                    }))
                                    .child("▾"),
                            )
                            .when(menu_open, |d| {
                                d.child(
                                    deferred(
                                        anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                                            div()
                                                .id(("prompt-start-session-menu", seq))
                                                .occlude()
                                                .on_mouse_down_out(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                                    if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                                        d.work_menu_open = false;
                                                    }
                                                    cx.notify();
                                                }))
                                                .mt(px(28.))
                                                .py_1()
                                                .min_w(px(195.))
                                                .bg(theme.popover)
                                                .border_1()
                                                .border_color(theme.border)
                                                .rounded_lg()
                                                .shadow_lg()
                                                .text_sm()
                                                .text_color(theme.fg)
                                                .child(
                                                    div()
                                                        .id(("prompt-start-session-other", seq))
                                                        .mx_1()
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(theme.row_selected))
                                                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                                            if let Some(d) = this.drawers.iter_mut().find(|d| d.seq == seq) {
                                                                d.work_menu_open = false;
                                                            }
                                                            this.start_from_prompt_doc(&doc_other, Some(other), window, cx);
                                                        }))
                                                        .child(format!("Start with {}", other.label())),
                                                ),
                                        ),
                                    )
                                    .with_priority(2),
                                )
                            })
                            .into_any_element(),
                    );
                }
                if doc.kind == crate::harness::HarnessKind::Plans && doc.tasks > 0 {
                    let plan_doc = doc.clone();
                    actions.push(
                        button("plan-run-blueprint", "icons/git_graph.svg", "Run Blueprint".into(), "Open this plan in Agents › Blueprints to execute its checklist".into(), true)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.drawers.clear();
                                this.navigate(Nav::Blueprints, false, window, cx);
                                for page in this.pages() {
                                    if let Page::Blueprints(page) = page {
                                        page.update(cx, |page, cx| page.focus_plan(&plan_doc, cx));
                                    }
                                }
                            }))
                            .into_any_element(),
                    );
                }
            }
            DrawerItem::Pull(pr) => {
                // One way in: the PR's page, which is its review's when it has
                // one. Review with Claude and Explain are on that page.
                let url = pr.url.clone();
                let paged = pr.clone();
                actions.push(
                    button("pr-page", "icons/pull_request.svg", "Open PR".into(), "Open this pull request's page: its review, checks, timeline and files".into(), true)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_pull_page(paged.clone(), window, cx)))
                        .into_any_element(),
                );
                actions.push(
                    github("pr-github", "Open this pull request on GitHub".into())
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                        .into_any_element(),
                );
                // The work session that opened it: its tab, or picked up again.
                if let Some(launch) = self.work_session_for_pr(pr, cx) {
                    let open = self.sessions.iter().any(|s| s.read(cx).launch.as_ref().is_some_and(|l| l.id == launch.id));
                    let (label, tip) = if open {
                        ("Open Session", format!("Show the {} session that opened this PR: {}", launch.provider.label(), launch.title))
                    } else {
                        ("Resume Session", format!("Pick up the {} session that opened this PR, {} carrying on: {}", launch.provider.label(), launch.provider.binary(), launch.title))
                    };
                    actions.push(
                        action("pr-resume", "icons/sparkle.svg", label.into(), tip)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.resume_launch(launch.clone(), window, cx)))
                            .into_any_element(),
                    );
                }
            }
        }
        actions
    }

    /// The parent and sub-issues, each opening a drawer on top.
    fn related(&self, drawer: &IssueDrawer, seq: usize, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |issue: &IssueItem, key: &'static str, cx: &mut Context<Self>| {
            let opened = issue.clone();
            div()
                .id((key, issue.number as usize))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(theme.tile))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.push_drawer(opened.clone(), cx)))
                .when(!issue.is_open(), |d| d.child(pill("Closed", theme.slot(6))))
                .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(issue.title.clone()))
                .child(div().text_color(theme.secondary).child(format!("#{}", issue.number)))
        };
        let heading = |text: String| div().pt_4().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(text);
        let mut section = div().flex().flex_col();
        if let Some(parent) = &drawer.parent {
            section = section.child(heading("Parent".into())).child(row(parent, "parent", cx));
        }
        if !drawer.sub_issues.is_empty() {
            let open = drawer.sub_issues.iter().filter(|i| i.is_open()).count();
            let parent = drawer.issue.id.clone();
            section = section
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .child(div().flex_1().child(heading(format!("Sub-issues · {open} of {} open", drawer.sub_issues.len()))))
                        .child(
                            div()
                                .id(("show-in-list", seq))
                                .pb_1()
                                .text_xs()
                                .text_color(theme.selected)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.navigate(Nav::Issues, false, window, cx);
                                    if let Page::Issues(page) = this.current_page() {
                                        page.update(cx, |page, cx| page.set_scope(Some(parent.clone()), cx));
                                    }
                                }))
                                .child("Show in list"),
                        ),
                )
                .children(drawer.sub_issues.iter().map(|issue| row(issue, "sub-issue", cx)));
        }
        section
    }

    /// The window's projects: those of the harness in its folder, never
    /// another's, so a window on gannin can't switch to orchard. Before the
    /// folder's been read again at launch, its harnesses as it had them when
    /// last opened; with no folder, none.
    fn folder_projects(&self, known: Vec<Project>) -> Vec<Project> {
        let Some(org) = &self.org else { return Vec::new() };
        let ours = |h: &crate::folders::Found| h.owner().is_none_or(|o| o.eq_ignore_ascii_case(org));
        let harnesses: Vec<crate::folders::Found> = match (&self.folder, &self.saved_folder) {
            (Some(folder), _) => folder.harnesses_of(org).into_iter().cloned().collect(),
            (None, Some(location)) => crate::folders::recent()
                .into_iter()
                .find(|r| r.location.key() == location.key())
                .map(|r| r.harnesses.into_iter().filter(|h| ours(h)).collect())
                .unwrap_or_default(),
            (None, None) => Vec::new(),
        };
        harnesses
            .into_iter()
            .map(|h| {
                let id = h.repo_id(org);
                known.iter().find(|p| p.id.eq_ignore_ascii_case(&id)).cloned().unwrap_or_else(|| Project {
                    name: h.name.clone().unwrap_or_else(|| h.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| id.clone())),
                    repos: h.repos.clone(),
                    id,
                })
            })
            .collect()
    }

    /// A new session, where the window's folder is: its harness's checkout
    /// there, and its server.
    fn new_launch(&self, flow: crate::launch::Flow, title: String, org: &str, harness: &str, branch: String, subject: Option<crate::launch::Subject>) -> crate::launch::Launch {
        let mut launch = crate::launch::Launch::new(flow, title, org, harness, branch, subject);
        if let Some(folder) = &self.folder {
            if let Some(found) = folder.harnesses.iter().find(|h| h.repo_id(org).eq_ignore_ascii_case(harness)) {
                launch.harness_path = found.path.clone();
            }
            launch.server = folder.location.server.clone();
        }
        launch
    }

    /// Opens a folder in this window, as Zed opens a project: reads what's
    /// in it (off the main thread, over ssh for a server's), takes its org
    /// and its harnesses as the projects, and offers to set up a harness
    /// when there's none. `asked`: the person picked it, so a failure says so.
    fn open_folder(&mut self, location: crate::folders::Location, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = None;
        self.opening = Some(location.place());
        cx.notify();
        let reading = location.clone();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx.background_executor().spawn(async move { crate::folders::inspect(&reading) }).await;
            this.update_in(cx, |this, window, cx| {
                this.opening = None;
                match opened {
                    Ok(opened) => this.opened(opened, window, cx),
                    Err(error) => {
                        if asked {
                            let _ = window.prompt(gpui::PromptLevel::Warning, &format!("Couldn't open {}", location.name()), Some(&error), &["OK"], cx);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn opened(&mut self, opened: crate::folders::Opened, window: &mut Window, cx: &mut Context<Self>) {
        let org = opened.org(&self.orgs);
        crate::folders::remember(&opened, org.as_deref());
        if let Some(server) = opened.location.server.clone().filter(|s| crate::servers::last_check(s).is_none()) {
            self.check_server(server, cx);
        }
        self.saved_folder = Some(opened.location.clone());
        let none = opened.harnesses.is_empty();
        self.folder = Some(opened.clone());
        let files_target = self.active_harness_target();
        for page in self.pages() {
            if let Page::HarnessFiles(page) = page {
                page.update(cx, |page, cx| page.set_target(files_target.clone(), cx));
            }
        }
        match org.clone() {
            Some(org) if self.org.as_deref() != Some(org.as_str()) => self.choose_org(org, window, cx),
            _ => self.load_settings(cx),
        }
        if none {
            self.offer_harness(opened, org, window, cx);
        }
        cx.notify();
    }

    /// A folder with no harness: asks whose it is when that's not clear,
    /// then offers Gannin's starter harness, set up as a local git repo.
    fn offer_harness(&mut self, opened: crate::folders::Opened, org: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let orgs = self.orgs.clone();
        let target = crate::folders::new_harness_path(&opened);
        let place = crate::folders::Location { path: target.clone(), server: opened.location.server.clone() }.place();
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "harness".into());
        cx.spawn_in(window, async move |this, cx| {
            let org = match org {
                Some(org) => org,
                None if orgs.len() == 1 => orgs[0].clone(),
                None => {
                    let mut buttons: Vec<&str> = orgs.iter().take(6).map(String::as_str).collect();
                    buttons.push("Cancel");
                    let Ok(answer) = this.update_in(cx, |_, window, cx| {
                        window.prompt(gpui::PromptLevel::Info, "Which org is this folder's harness for?", Some("There's no harness here yet, and nothing in the folder says whose it is."), &buttons, cx)
                    }) else {
                        return;
                    };
                    match answer.await {
                        Ok(i) if i < orgs.len().min(6) => orgs[i].clone(),
                        _ => return,
                    }
                }
            };
            let detail = format!(
                "There's no harness in {}. Set one up at {place}: the starter files Gannin's Set Up Harness makes (CLAUDE.md, plans, requirements, decisions, findings, skills, prompts and Gannin's settings), committed to a new git repo.\n\nNothing goes to GitHub. Create {org}/{name} there and push when you're ready.",
                opened.location.place()
            );
            let Ok(answer) = this.update_in(cx, |_, window, cx| window.prompt(gpui::PromptLevel::Info, "Set up a harness here?", Some(&detail), &["Set Up Harness", "Not Now"], cx)) else {
                return;
            };
            if answer.await != Ok(0) {
                return;
            }
            let (folder, wanted) = (opened.clone(), org.clone());
            let made = cx.background_executor().spawn(async move { crate::folders::set_up_harness(&folder, &wanted) }).await;
            this.update_in(cx, |this, window, cx| match made {
                Ok(_) => this.open_folder(opened.location.clone(), true, window, cx),
                Err(error) => {
                    let _ = window.prompt(gpui::PromptLevel::Warning, "Couldn't set up the harness", Some(&error), &["OK"], cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Open Folder: the system's folder picker, for a folder on this Mac.
    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = None;
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.open_folder(crate::folders::Location::here(path), true, window, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn choose_org(&mut self, org: String, window: &mut Window, cx: &mut Context<Self>) {
        self.org = Some(org.clone());
        self.inspector = None;
        self.drawers.clear();
        self.switcher = None;
        // The new org's projects arrive with its settings.
        self.projects.clear();
        self.project = None;
        self.issues.update(cx, |page, cx| page.set_org(Some(org.clone()), cx));
        self.harness_counts.clear();
        if self.harness_open {
            self.load_harness_counts(cx);
        }
        let harnesses = crate::projects::harness_repos(&org);
        for page in self.pages() {
            match page {
                Page::Issues(page) => page.update(cx, |page, cx| {
                    page.set_focus(None, cx);
                    page.set_org(Some(org.clone()), cx)
                }),
                Page::Prs(page) => page.update(cx, |page, cx| {
                    page.set_focus(None, cx);
                    page.set_org(Some(org.clone()), cx)
                }),
                Page::Ci(page) => page.update(cx, |page, cx| {
                    page.set_focus(None, cx);
                    page.set_org(Some(org.clone()), cx)
                }),
                Page::Scorecard(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), cx)),
                Page::Activity(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), cx)),
                Page::Harness(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), cx)),
                Page::SchedulePreview(page) => page.update(cx, |page, cx| page.set_context(Some(org.clone()), harnesses.first().cloned(), harnesses.clone(), cx)),
                Page::AgentMetrics(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), cx)),
                Page::Releases(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), cx)),
                Page::Settings(page) => page.update(cx, |page, cx| page.set_org(Some(org.clone()), window, cx)),
                Page::Scans(page) => page.update(cx, |page, cx| page.set_context(Some(org.clone()), harnesses.first().cloned(), cx)),
                Page::Sbom(page) => page.update(cx, |page, cx| page.set_context(Some(org.clone()), harnesses.first().cloned(), cx)),
                Page::Blueprints(page) => {
                    let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
                    page.update(cx, |page, cx| page.set_context(Some(org.clone()), harnesses.first().cloned(), server, cx))
                }
                _ => {}
            }
        }
        self.load_settings(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn open_switcher(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let current = match pick {
            Pick::Folder => self.folder.as_ref().map(|f| f.location.key()),
            Pick::Project => self.project.clone(),
        };
        let highlighted = self.switcher_items(pick, "").iter().position(|(_, key)| Some(key) == current.as_ref()).unwrap_or(0);
        self.switcher = Some(Switcher { pick, query: String::new(), highlighted, server: None });
        window.focus(&self.switcher_focus, cx);
        cx.notify();
    }

    fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.switcher = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// What a switcher lists, as (label, key), narrowed by `query`.
    fn switcher_items(&self, pick: Pick, query: &str) -> Vec<(String, String)> {
        let query = query.to_lowercase();
        let all: Vec<(String, String)> = match pick {
            Pick::Folder => crate::folders::recent().into_iter().map(|r| (r.location.name(), r.location.key())).collect(),
            Pick::Project => self.projects.iter().map(|p| (p.name.clone(), p.id.clone())).collect(),
        };
        all.into_iter().filter(|(label, _)| label.to_lowercase().contains(&query)).collect()
    }

    fn choose(&mut self, pick: Pick, key: String, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Folder => {
                if let Some(recent) = crate::folders::recent().into_iter().find(|r| r.location.key() == key) {
                    self.open_folder(recent.location, true, window, cx);
                }
            }
            Pick::Project => self.choose_project(key, window, cx),
        }
    }

    /// The switcher's search field, by hand: GPUI has no text input of its
    /// own (Zed's is its editor), so this takes printable keys and Backspace.
    fn switcher_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switcher) = self.switcher.as_ref() else { return };
        let pick = switcher.pick;
        let matches = self.switcher_items(pick, &switcher.query);
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            // Typing a path on a server: Escape goes back to the list.
            "escape" if switcher.server.is_some() => {
                cx.stop_propagation();
                if let Some(switcher) = self.switcher.as_mut() {
                    switcher.server = None;
                    switcher.query.clear();
                    switcher.highlighted = 0;
                }
                cx.notify();
                return;
            }
            "enter" if switcher.server.is_some() => {
                cx.stop_propagation();
                let path = switcher.query.trim().to_string();
                if let (Some(server), false) = (switcher.server.clone(), path.is_empty()) {
                    self.open_folder(crate::folders::Location { path: PathBuf::from(path), server: Some(server) }, true, window, cx);
                }
                return;
            }
            "escape" => {
                cx.stop_propagation();
                return self.close_switcher(window, cx);
            }
            "enter" => {
                if let Some((_, key)) = matches.get(switcher.highlighted).cloned() {
                    self.choose(pick, key, window, cx);
                }
                return;
            }
            _ => {}
        }
        let Some(switcher) = self.switcher.as_mut() else { return };
        match keystroke.key.as_str() {
            "down" => switcher.highlighted = (switcher.highlighted + 1).min(matches.len().saturating_sub(1)),
            "up" => switcher.highlighted = switcher.highlighted.saturating_sub(1),
            "backspace" => {
                switcher.query.pop();
                switcher.highlighted = 0;
            }
            _ => {
                let modified = keystroke.modifiers.platform || keystroke.modifiers.control;
                match &keystroke.key_char {
                    Some(text) if !modified && !text.chars().any(char::is_control) => {
                        switcher.query.push_str(text);
                        switcher.highlighted = 0;
                    }
                    _ => return,
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edge) = self.resizing else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            cx.notify();
            return;
        }
        let size = window.viewport_size();
        let width = f32::from(size.width);
        let x = f32::from(event.position.x);
        match edge {
            Edge::Sidebar => self.sidebar_width = x.clamp(180.0, 420.0),
            Edge::Harness => {
                let left = if self.sidebar_open { self.sidebar_width } else { 0. };
                self.harness_width = (x - left).clamp(180.0, 420.0)
            }
            Edge::Inspector => self.inspector_width = (width - x).clamp(260.0, 640.0),
        }
        cx.notify();
    }

    fn resize_handle(&self, id: &'static str, edge: Edge, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = div()
            .id(id)
            .absolute()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    this.resizing = Some(edge);
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        match edge {
            Edge::Sidebar | Edge::Harness => handle.top_0().bottom_0().right(px(-3.)).w(px(6.)).cursor_col_resize(),
            Edge::Inspector => handle.top_0().bottom_0().left(px(-3.)).w(px(6.)).cursor_col_resize(),
        }
    }

    // MARK: Title bar

    fn title_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // The folder open, as Zed names a window's project; its org beside
        // it when the name doesn't say. A window from before folders shows
        // its org until its folder's read.
        let label = match (&self.opening, &self.folder, &self.org) {
            (Some(place), _, _) => format!("Opening {place}"),
            (None, Some(folder), _) => folder.location.name(),
            (None, None, Some(org)) => org.clone(),
            (None, None, None) => "Open a Folder".into(),
        };
        let org_beside = self.folder.as_ref().zip(self.org.as_ref()).filter(|(f, org)| !f.location.name().eq_ignore_ascii_case(org)).map(|(_, org)| org.clone());
        let server = self.folder.as_ref().and_then(|f| f.location.server.clone());
        div()
            .id("title-bar")
            .h(px(TITLE_BAR))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .pl(px(TRAFFIC_LIGHTS))
            .pr_3()
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.border)
            // A double click zooms, as the system title bar does.
            .on_click(|event: &ClickEvent, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            // A window on a server has its host first, as Zed's.
            .when_some(server, |d, server| d.child(self.host_button(&server, theme, cx)))
            .child(self.switcher_button(Pick::Folder, label, theme, cx))
            .when_some(org_beside, |d, org| d.child(div().text_sm().text_color(theme.tertiary).child(org)))
            // Open Remote Folder from a window on this Mac shows the popover here.
            .when(self.folder.as_ref().is_none_or(|f| f.location.server.is_none()), |d| d.when_some(self.remotes_popover(), |d, popover| d.child(popover)))
            .when(!self.projects.is_empty(), |d| {
                let name = self
                    .projects
                    .iter()
                    .find(|p| Some(&p.id) == self.project.as_ref())
                    .map_or_else(|| "No project".to_string(), |p| p.name.clone());
                d.child(div().text_color(theme.tertiary).child("/")).child(self.switcher_button(Pick::Project, name, theme, cx))
            })
            .when(self.active_harness_target().is_some(), |d| {
                let active = self.current() == Some(Nav::HarnessFiles);
                d.child(
                    div()
                        .id("title-harness-files")
                        .ml_1()
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(if active { theme.fg } else { theme.secondary })
                        .when(active, |d| d.bg(theme.row_selected))
                        .hover(|s| s.bg(theme.row_selected))
                        .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Browse and upload files in the connected harness".into())).into())
                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.navigate(Nav::HarnessFiles, event.modifiers().platform, window, cx);
                        }))
                        .child(gpui::svg().path("icons/folder.svg").size(px(13.)).text_color(if active { theme.fg } else { theme.secondary }))
                        .child("Files"),
                )
            })
            .child(div().flex_1())
            .child({
                let active = self.voice_hud.is_some();
                let listening = self.voice_hud.as_ref().is_some_and(|h| h.dictation.is_active());
                let key = crate::dictate::current_command_shortcut().display();
                let tip = format!("Voice Command Bar ({key}) — navigate, filter PRs/issues, or start sessions by speech");
                div()
                    .id("title-voice-cmd")
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(if listening {
                        theme.critical()
                    } else if active {
                        theme.selected
                    } else {
                        theme.border
                    })
                    .when(listening, |d| d.bg(theme.critical().opacity(0.15)).text_color(theme.critical()))
                    .when(!listening && active, |d| d.bg(theme.row_selected).text_color(theme.fg))
                    .when(!active, |d| d.text_color(theme.secondary).hover(|s| s.bg(theme.row_selected).text_color(theme.fg)))
                    .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_voice_hud(false, window, cx);
                    }))
                    .child(gpui::svg().path(crate::icons::MIC).size(px(12.)).text_color(if listening { theme.critical() } else if active { theme.fg } else { theme.secondary }))
                    .child(if listening { "Listening…".to_string() } else { format!("Command  {key}") })
            })
            .child({
                let mode_on = self.voice_mode.is_some();
                let phase = self.voice_mode.as_ref().map(|m| m.phase);
                let (label, tint) = match phase {
                    Some(VoiceModePhase::Listening) => ("Listening…", theme.critical()),
                    Some(VoiceModePhase::Thinking) => ("Thinking…", theme.selected),
                    Some(VoiceModePhase::Speaking) => ("Speaking…", theme.good()),
                    None => ("Talk", theme.secondary),
                };
                div()
                    .id("title-voice-mode")
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_xs()
                    .border_1()
                    .border_color(if mode_on { tint } else { theme.border })
                    .when(mode_on, |d| d.bg(tint.opacity(0.15)).text_color(tint))
                    .when(!mode_on, |d| d.text_color(theme.secondary).hover(|s| s.bg(theme.row_selected).text_color(theme.fg)))
                    .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Start continuous two-way Voice Mode — talk to Gannin and hear replies aloud".into())).into())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_voice_mode(window, cx);
                    }))
                    .child(div().size(px(6.)).rounded_full().bg(if mode_on { tint } else { theme.secondary.opacity(0.6) }))
                    .child(label)
            })
            .when(crate::state::beside(), |d| {
                d.child(div().px_2().py_0p5().rounded_md().text_xs().bg(theme.orange().opacity(0.18)).text_color(theme.orange()).child("Test Copy"))
            })
            .children(self.update_pill(theme, cx))
            .child(self.account(theme, cx))
    }

    /// The server a window's folder is on, as Zed's remote project button:
    /// its icon with the last check's dot, and its name. It opens Remotes.
    fn host_button(&self, server: &crate::servers::Server, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, tint) = crate::remotes::status(crate::servers::last_check(server).as_ref(), self.checking_servers.contains(&server.key()), theme);
        let open = self.remotes.is_some();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("host-button")
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_sm()
                    .when(open, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_remotes(window, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(gpui::svg().path("icons/server.svg").size(px(14.)).text_color(theme.fg))
                            .child(div().absolute().right(px(-2.)).bottom(px(-1.)).size(px(6.)).rounded_full().border_1().border_color(theme.sidebar).bg(tint)),
                    )
                    .child(div().max_w(px(140.)).truncate().child(server.name())),
            )
            .when_some(self.remotes_popover(), |d, popover| d.child(popover))
    }

    fn remotes_popover(&self) -> Option<impl IntoElement> {
        let remotes = self.remotes.clone()?;
        Some(deferred(anchored().snap_to_window_with_margin(px(8.)).child(remotes)).with_priority(2))
    }

    fn toggle_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remotes.is_some() {
            return self.close_remotes(window, cx);
        }
        self.switcher = None;
        let remotes = cx.new(|cx| crate::remotes::Remotes::new(window, cx));
        self._remotes_subscription = Some(cx.subscribe_in(&remotes, window, |this, _, event: &crate::remotes::RemotesEvent, window, cx| match event {
            crate::remotes::RemotesEvent::Dismiss => this.close_remotes(window, cx),
            crate::remotes::RemotesEvent::Open(location) => {
                this.close_remotes(window, cx);
                this.open_folder(location.clone(), true, window, cx);
            }
            crate::remotes::RemotesEvent::OpenOn(server) => {
                this.close_remotes(window, cx);
                this.open_switcher(Pick::Folder, window, cx);
                if let Some(switcher) = this.switcher.as_mut() {
                    switcher.server = Some(server.clone());
                    switcher.query = "~/".into();
                    switcher.highlighted = 0;
                }
            }
        }));
        window.focus(&remotes.read(cx).focus_handle(), cx);
        self.remotes = Some(remotes);
        cx.notify();
    }

    fn close_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remotes = None;
        self._remotes_subscription = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Checks a server off the main thread, for the host button's dot.
    fn check_server(&mut self, server: crate::servers::Server, cx: &mut Context<Self>) {
        if !self.checking_servers.insert(server.key()) {
            return;
        }
        let key = server.key();
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async move { crate::servers::check(&server) }).await;
            this.update(cx, |this, cx| {
                this.checking_servers.remove(&key);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A title bar button opening its switcher, drawn beneath it, as Zed's
    /// branch picker: the org as plain text, the project as a tinted chip.
    fn switcher_button(&self, pick: Pick, label: String, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.switcher.as_ref().is_some_and(|s| s.pick == pick);
        let chip = pick == Pick::Project;
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(match pick {
                        Pick::Folder => "folder-button",
                        Pick::Project => "project-button",
                    })
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .map(|d| {
                        if chip {
                            d.text_color(theme.selected).when(open, |d| d.bg(theme.row_selected))
                        } else {
                            d.text_color(theme.fg).when(open, |d| d.bg(theme.row_selected))
                        }
                    })
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if open {
                            this.close_switcher(window, cx);
                        } else {
                            this.open_switcher(pick, window, cx);
                        }
                    }))
                    .child(label),
            )
            .when_some(self.switcher.as_ref().filter(|_| open), |d, switcher| {
                d.child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(self.switcher_panel(switcher, theme, cx))).with_priority(2))
            })
    }

    /// Reads how many documents of each kind the org's harnesses hold, off
    /// the main thread, for the Harness panel.
    fn load_harness_counts(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.org.clone() else { return };
        cx.spawn(async move |this, cx| {
            let counts = cx.background_executor().spawn(async move { crate::harness::counts(&crate::harness::load(&org)) }).await;
            this.update(cx, |this, cx| {
                this.harness_counts = counts;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows or hides the Harness panel; its counts load as it opens.
    fn toggle_harness(&mut self, cx: &mut Context<Self>) {
        self.harness_open = !self.harness_open;
        if self.harness_open {
            self.load_harness_counts(cx);
        }
    }

    // MARK: Status bar

    /// Along the foot of the window, as Zed's: panel toggles at each end
    /// and the page's own status between them.
    fn status_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = |id: &'static str, icon: &'static str, tip: &'static str, on: bool, cx: &mut Context<Self>, action: fn(&mut Self, &mut Context<Self>)| {
            div()
                .id(id)
                .p_1()
                .rounded_md()
                .cursor_pointer()
                .when(on, |d| d.bg(theme.row_selected))
                .hover(|s| s.bg(theme.row_selected))
                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.to_string())).into())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    action(this, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(gpui::svg().path(icon).size(px(16.)).text_color(if on { theme.fg } else { theme.secondary }))
        };
        div()
            .h(px(28.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px_2()
            .bg(theme.sidebar)
            .border_t_1()
            .border_color(theme.border)
            .child(toggle("toggle-sidebar", "icons/list_tree.svg", "Navigation  ⌘1", self.sidebar_open, cx, |this, _| {
                this.sidebar_open = !this.sidebar_open
            }))
            .child(toggle("toggle-harness", "icons/book.svg", "Harness  ⌘2", self.harness_open, cx, |this, cx| this.toggle_harness(cx)))
            // Where the tabs go: down a column on the left, or across the top.
            .child(self.tabs_layout(theme, cx))
            .child(div().flex_1())
            .children(self.due_button(theme, cx))
            .when(self.viewer.is_some(), |d| d.child(self.sync_button(theme, cx)))

    }

    /// How many todos are due today or overdue, opening Marra's Todos; none
    /// when nothing's due.
    fn due_button(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = crate::notes::NotesStore::get(cx);
        let today = chrono::Local::now().date_naive();
        let (count, overdue, first) = {
            let s = store.read(cx);
            let due = crate::todos::due_now(&s.todos, today);
            let now = chrono::Local::now().naive_local();
            (due.len(), due.iter().any(|t| t.overdue(now) || t.when().is_some_and(|(d, time)| crate::todos::due_label(d, time, now).1 == crate::todos::Urgency::Imminent)), due.first().map(|t| t.text.clone()))
        };
        let first = first?;
        let colour = crate::note_editor::due_colour(if overdue { crate::todos::Urgency::Overdue } else { crate::todos::Urgency::Today }, theme);
        let tip = if count == 1 { format!("Due: {first}") } else { format!("{count} todos due, first: {first}") };
        Some(
            div()
                .id("todos-due")
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1p5()
                .mr_2()
                .rounded_md()
                .text_xs()
                .text_color(colour)
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                .on_click(|_, _, cx| cx.defer(|cx| crate::marra_view::show_thread(Some("todos".into()), cx)))
                .child(div().size(px(6.)).rounded_full().bg(colour))
                .child(if count == 1 { "1 todo due".to_string() } else { format!("{count} todos due") })
                .into_any_element(),
        )
    }

    /// The tab layout as one button: its icon is the layout in use, and a
    /// click switches to the other.
    fn tabs_layout(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, tip) = if self.tabs_on_left { (crate::icons::TABS_LEFT, "Tabs down the left; click for across the top  ⌘3") } else { (crate::icons::TABS_TOP, "Tabs across the top; click for down the left  ⌘3") };
        div()
            .id("tabs-layout")
            .p_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(theme.row_selected))
            .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.to_string())).into())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.tabs_on_left = !this.tabs_on_left;
                cx.notify();
            }))
            .child(gpui::svg().path(icon).size(px(16.)).text_color(theme.secondary))
    }

    // MARK: Sidebar

    fn sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        let mut rows: Vec<AnyElement> = Vec::new();
        for section in sections() {
            let collapsed = self.collapsed_sections.contains(section.id);
            if let Some(title) = section.title {
                let id = section.id;
                rows.push(
                    div()
                        .id(id)
                        .flex()
                        .flex_row()
                        .items_center()
                        .mt_3()
                        .mb_0p5()
                        .px_2()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.tertiary)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.collapsed_sections.remove(id) {
                                this.collapsed_sections.insert(id);
                            }
                            cx.notify();
                        }))
                        .child(div().flex_1().child(title))
                        .child(if collapsed { "▸" } else { "▾" })
                        .into_any_element(),
                );
            }
            if collapsed {
                continue;
            }
            for row in section.rows {
                match row {
                    Row::Item(nav) => rows.push(self.nav_row(nav, 0, None, current, theme, cx).into_any_element()),
                    Row::Group(nav, children) => {
                        let expanded = self.expanded_groups.contains(&nav);
                        rows.push(self.nav_row(nav, 0, Some(expanded), current, theme, cx).into_any_element());
                        if expanded {
                            if children.is_empty() {
                                rows.push(
                                    div()
                                        .pl(px(34.))
                                        .py_0p5()
                                        .text_xs()
                                        .text_color(theme.tertiary)
                                        .child("Not loaded yet")
                                        .into_any_element(),
                                );
                            }
                            for child in children {
                                rows.push(self.nav_row(child, 1, None, current, theme, cx).into_any_element());
                            }
                        }
                    }
                }
            }
        }

        div()
            .relative()
            .w(px(self.sidebar_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().id("nav").flex_1().min_h_0().overflow_y_scroll().px_2().pb_3().children(rows))
            // Settings at the very foot, below the sections, as it scrolls.
            .child(div().flex_none().px_2().py_1().border_t_1().border_color(theme.border).child(self.nav_row(Nav::Settings, 0, None, current, theme, cx)))
            .child(self.resize_handle("resize-sidebar", Edge::Sidebar, cx))
    }

    /// The team's harness: its kinds of document, each with a count, beside
    /// the navigation.
    fn harness_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        div()
            .relative()
            .w(px(self.harness_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("harness-panel")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .child(div().mt_3().mb_0p5().px_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.tertiary).child("Harness"))
                    .child(self.nav_row(Nav::HarnessFiles, 0, None, current, theme, cx))
                    .children(crate::harness::HarnessKind::ALL.into_iter().map(|kind| self.nav_row(Nav::Harness(kind), 0, None, current, theme, cx))),
            )
            .child(self.resize_handle("resize-harness", Edge::Harness, cx))
    }

    /// A row: icon slot, title, and a disclosure triangle for a group.
    fn nav_row(
        &self,
        nav: Nav,
        depth: usize,
        expanded: Option<bool>,
        current: Option<Nav>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = current == Some(nav);
        div()
            .id(SharedString::from(format!("nav-{nav:?}")))
            .h(px(26.))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .pl(px(8. + depth as f32 * 18.))
            .pr_2()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(theme.row_selected))
            .when(!selected, |d| d.hover(|s| s.bg(theme.row_selected.opacity(0.5))))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.navigate(nav, event.modifiers().platform, window, cx)
            }))
            // Each page's icon, the one its tab shows.
            .child(div().w(px(16.)).flex().justify_center().child(gpui::svg().path(nav_icon(nav)).size(px(14.)).text_color(if selected { theme.fg } else { theme.secondary })))
            .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(nav.title()))
            .when_some(
                match nav {
                    Nav::Harness(kind) => self.harness_counts.get(&kind).copied(),
                    _ => None,
                },
                |d, count| d.child(div().text_xs().text_color(theme.secondary).child(count.to_string())),
            )
            .when_some(expanded, |d, expanded| {
                d.child(
                    div()
                        .id(SharedString::from(format!("disclose-{nav:?}")))
                        .px_1()
                        .text_xs()
                        .text_color(theme.tertiary)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.expanded_groups.remove(&nav) {
                                this.expanded_groups.insert(nav);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(if expanded { "▾" } else { "▸" }),
                )
            })
    }

    // MARK: Tabs and pages

    /// A tab's name: the one given it, else its page's (a session's from
    /// its terminal).
    fn tab_name(&self, tab: &Tab, cx: &App) -> String {
        // The tab New Issue shows over says so.
        if self.new_issue.as_ref().is_some_and(|s| s.showing && s.tab == tab.id) {
            return "New Issue".into();
        }
        if let Some(name) = &tab.name {
            return name.clone();
        }
        if let Page::Pull(page) = &tab.page {
            return page.read(cx).tab_title();
        }
        Self::page_name(self, tab.nav, cx)
    }

    fn page_name(&self, nav: Nav, cx: &App) -> String {
        match nav {
            Nav::Session(id) => self.session(id, cx).map_or("Session".into(), |p| p.read(cx).title(cx)),
            nav => nav.title().into(),
        }
    }

    /// Opens the tab's name in an editor with it all selected.
    fn start_rename(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return };
        let name = self.tab_name(tab, cx);
        let field = cx.new(|cx| {
            let mut field = editor::Editor::single_line(window, cx);
            field.set_text(name, window, cx);
            field.select_all(&editor::actions::SelectAll, window, cx);
            field
        });
        // Clicking away keeps the name.
        self._rename_subscription = Some(cx.subscribe(&field, |this, _, event: &editor::EditorEvent, cx| {
            if matches!(event, editor::EditorEvent::Blurred) {
                this.finish_rename(true, cx);
            }
        }));
        let handle = field.focus_handle(cx);
        self.renaming = Some((id, field));
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Keeps the name typed; an empty one, or the page's own, clears it, so
    /// the tab is ordinary again.
    fn finish_rename(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some((id, field)) = self.renaming.take() else { return };
        self._rename_subscription = None;
        if keep {
            let name = field.read(cx).text(cx).trim().to_string();
            let Some(index) = self.tabs.iter().position(|t| t.id == id) else { return };
            let own = self.page_name(self.tabs[index].nav, cx);
            self.tabs[index].name = (!name.is_empty() && name != own).then_some(name);
        }
        cx.notify();
    }

    /// Enter keeps the name and Escape drops it, before the editor sees them.
    fn rename_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keep = match event.keystroke.key.as_str() {
            "enter" => true,
            "escape" => false,
            _ => return,
        };
        cx.stop_propagation();
        self.finish_rename(keep, cx);
        self.focus_current(window, cx);
    }

    /// Drops a dragged tab onto another's place; the active tab stays active.
    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let active = self.tabs.get(self.active).map(|t| t.id);
        let moved = self.tabs.remove(from);
        self.tabs.insert(to, moved);
        if let Some(active) = active {
            self.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(0);
        }
        cx.notify();
    }

    fn tab_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(32.))
            .flex_none()
            .flex()
            .flex_row()
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.border)
            .child(self.tab_filter_menu(theme, cx))
            .child(self.tab_search_box(false, theme, cx))
            .child(self.tabs(false, theme, cx))
            .child(self.pause_controls(false, theme, cx))
            .child(self.new_menu(theme, cx))
    }

    /// Pause All stops every session that's working, as Esc in each would;
    /// Resume All tells just those to carry on. Ended ones, and ones you've
    /// since spoken to (working again), are left alone.
    fn pause_all(&mut self, cx: &mut Context<Self>) {
        for session in self.sessions.clone() {
            if session.read(cx).state == State::Working {
                let id = session.read(cx).id;
                session.update(cx, |s, cx| s.interrupt(cx));
                self.paused_sessions.insert(id);
            }
        }
        cx.notify();
    }

    fn resume_all(&mut self, cx: &mut Context<Self>) {
        let paused = std::mem::take(&mut self.paused_sessions);
        for session in self.sessions.clone() {
            let page = session.read(cx);
            if paused.contains(&page.id) && !matches!(page.state, State::Ended | State::Working) {
                session.update(cx, |s, cx| s.tell(RESUME, cx));
            }
        }
        cx.notify();
    }

    /// Whether a session can be sent a message: an agent one (not a
    /// plain terminal, where it'd run as a command) that hasn't ended.
    fn messageable(&self, id: u32, cx: &App) -> bool {
        self.session(id, cx).is_some_and(|p| {
            let p = p.read(cx);
            p.kind.is_agent() && p.state != State::Ended
        })
    }

    /// Opens Message with every session the tab bar shows picked, so a
    /// filter or search narrows who gets it; closes it when open.
    fn toggle_broadcast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.broadcast.take().is_some() {
            cx.notify();
            return;
        }
        let picked = self
            .tabs
            .iter()
            .filter(|t| self.tab_shows(t, cx))
            .filter_map(|t| match t.nav {
                Nav::Session(id) if self.messageable(id, cx) => Some(id),
                _ => None,
            })
            .collect();
        let field = cx.new(|cx| {
            let mut field = editor::Editor::auto_height(1, 6, window, cx);
            field.set_placeholder_text("Message the sessions ticked", window, cx);
            field
        });
        window.focus(&field.focus_handle(cx), cx);
        let org = self.org.clone();
        let shortcuts = cx.new(|cx| {
            let mut bar = crate::shortcuts::ShortcutBar::new();
            if let Some(org) = &org {
                if let Some(harness) = crate::projects::harness_repos(org).first() {
                    bar.set_place(org, harness, cx);
                }
            }
            bar
        });
        let sent = cx.subscribe_in(&shortcuts, window, |this, _, event: &crate::shortcuts::SendShortcut, window, cx| this.send_to_picked(event.0.clone(), window, cx));
        self.broadcast = Some(Broadcast { field, picked, shortcuts, _shortcut_sent: sent });
        cx.notify();
    }

    /// Types the message into each session ticked, as if typed there; a
    /// working one queues it for after its turn, as Claude Code does.
    fn send_broadcast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(broadcast) = &self.broadcast else { return };
        let text = broadcast.field.read(cx).text(cx).trim().to_string();
        self.send_to_picked(text, window, cx);
    }

    /// Sends `text` to each session ticked, then closes Message.
    fn send_to_picked(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(broadcast) = &self.broadcast else { return };
        let picked: Vec<u32> = broadcast.picked.iter().copied().filter(|id| self.messageable(*id, cx)).collect();
        if text.is_empty() || picked.is_empty() {
            return;
        }
        for id in picked {
            if let Some(session) = self.session(id, cx).cloned() {
                session.update(cx, |s, cx| s.tell(&text, cx));
            }
        }
        self.broadcast = None;
        self.focus_current(window, cx);
        cx.notify();
    }

    /// Message's composer, along the bottom: who it goes to, the text, and
    /// Send. Enter sends, Shift-Enter starts a new line, Escape closes.
    fn broadcast_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let broadcast = self.broadcast.as_ref()?;
        let all: Vec<u32> = self
            .tabs
            .iter()
            .filter_map(|t| match t.nav {
                Nav::Session(id) if self.messageable(id, cx) => Some(id),
                _ => None,
            })
            .collect();
        let count = broadcast.picked.iter().filter(|id| all.contains(id)).count();
        let ready = count > 0 && !broadcast.field.read(cx).text(cx).trim().is_empty();
        broadcast.shortcuts.update(cx, |bar, cx| bar.set_enabled(count > 0, cx));
        let link = |id: &'static str, label: &'static str| {
            div().id(id).flex_none().px_1p5().rounded_sm().text_sm().cursor_pointer().text_color(theme.secondary).hover(|s| s.bg(theme.row_selected).text_color(theme.fg)).child(label)
        };
        let button = |id: &'static str, label: String, prominent: bool, enabled: bool| {
            div()
                .id(id)
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .map(|d| if prominent { d.bg(theme.selected).text_color(theme.on_selected) } else { d.border_1().border_color(theme.border) })
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                .when(!enabled, |d| d.opacity(0.4))
                .child(label)
        };
        let every = all.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .min_h(px(FOOT_HEIGHT))
                .py_1()
                .bg(theme.selected.opacity(0.16))
                .border_t_1()
                .border_color(theme.selected.opacity(0.6))
                .child(div().flex_none().text_sm().font_weight(FontWeight::MEDIUM).child(format!("Message {count} of {}", all.len())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg)
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                            "enter" if !event.keystroke.modifiers.shift => {
                                cx.stop_propagation();
                                this.send_broadcast(window, cx);
                            }
                            "escape" => {
                                cx.stop_propagation();
                                this.broadcast = None;
                                this.focus_current(window, cx);
                                cx.notify();
                            }
                            _ => cx.notify(),
                        }))
                        .child(broadcast.field.clone()),
                )
                // A shortcut goes to every session ticked, as Send would.
                .child(broadcast.shortcuts.clone())
                .child(link("broadcast-all", "All").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(b) = this.broadcast.as_mut() {
                        b.picked = every.iter().copied().collect();
                    }
                    cx.notify();
                })))
                .child(link("broadcast-none", "None").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(b) = this.broadcast.as_mut() {
                        b.picked.clear();
                    }
                    cx.notify();
                })))
                .child(button("broadcast-send", if count == 1 { "Send to 1".into() } else { format!("Send to {count}") }, true, ready).when(ready, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.send_broadcast(window, cx)))
                })),
        )
    }

    /// Pause All and Resume All (as icons with a count) and Message: beside
    /// the "+" in the tab bar, along the foot of the tab column. Pause and
    /// Resume show only when they'd do something, Message while a Claude
    /// Code session can take one.
    fn pause_controls(&self, vertical: bool, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let working = self.sessions.iter().filter(|s| s.read(cx).state == State::Working).count();
        let can_message = self.sessions.iter().any(|s| self.messageable(s.read(cx).id, cx));
        let messaging = self.broadcast.is_some();
        let paused = self.paused_sessions.iter().filter(|id| self.session(**id, cx).is_some_and(|s| s.read(cx).state != State::Ended)).count();
        let button = |id: &'static str, label: String, tip: String| {
            div()
                .id(id)
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .text_color(theme.secondary)
                .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                .child(label)
        };
        let icon_button = |id: &'static str, icon: &'static str, count: usize, tip: String| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .text_color(theme.secondary)
                .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into())
                .child(gpui::svg().path(icon).size(px(13.)).text_color(theme.secondary))
                .child(count.to_string())
        };
        div()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            // Along the column's foot it takes the width, Pause and Resume
            // at the right.
            .map(|d| if vertical { d.flex_1().min_w_0() } else { d.flex_none() })
            .when(!vertical && (working > 0 || paused > 0 || can_message), |d| d.px_1().border_l_1().border_color(theme.border))
            // Message, or while a message is being written, Cancel in its
            // place (the strip along the foot is the composer's).
            .when(can_message || messaging, |d| {
                d.child(
                    button(
                        "message-sessions",
                        if messaging { "Cancel".into() } else { "Message agents".into() },
                        if messaging { "Close the message without sending it".into() } else { "Send one message to several agent sessions: tick them in the tabs".into() },
                    )
                    .border_1()
                    .border_color(theme.border)
                    .when(messaging, |b| b.bg(theme.bg).text_color(theme.fg))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.toggle_broadcast(window, cx);
                    })),
                )
            })
            .when(vertical, |d| d.child(div().flex_1()))
            .when(working > 0, |d| {
                d.child(icon_button("pause-all", "icons/debug_pause.svg", working, format!("Pause All: stop the {working} working {}, as Esc in each", if working == 1 { "session" } else { "sessions" })).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.pause_all(cx);
                })))
            })
            .when(paused > 0, |d| {
                d.child(icon_button("resume-all", "icons/play_filled.svg", paused, format!("Resume All: tell the {paused} {} Pause All stopped to carry on", if paused == 1 { "session" } else { "sessions" })).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.resume_all(cx);
                })))
            })
    }

    /// The tabs in a column on the left (View › Toggle Tabs on Left): the
    /// bar's filter, search and "+" across its top, the tabs listed below,
    /// each group's heading a row of its own.
    fn tab_column(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(240.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(self.tab_filter_menu(theme, cx))
                    .child(div().flex_1().min_w_0().h_full().child(self.tab_search_box(true, theme, cx)))
                    .child(self.new_menu(theme, cx)),
            )
            .child(self.tabs(true, theme, cx))
            // Pause, Resume and Message along the foot of the column, when
            // any of them would show.
            .when(self.sessions.iter().any(|p| p.read(cx).state == State::Working || self.messageable(p.read(cx).id, cx)) || !self.paused_sessions.is_empty(), |d| {
                // As tall as the composer beside it, and its tint while a
                // message is written, so the two read as one strip.
                let messaging = self.broadcast.is_some();
                d.child(
                    div()
                        .flex_none()
                        .h(px(FOOT_HEIGHT))
                        .flex()
                        .flex_row()
                        .items_center()
                        .px_2()
                        .border_t_1()
                        .map(|d| if messaging { d.bg(theme.selected.opacity(0.16)).border_color(theme.selected.opacity(0.6)) } else { d.border_color(theme.border) })
                        .child(self.pause_controls(true, theme, cx)),
                )
            })
    }

    /// The "+" at the right of the tab bar, as the Claude Code window's in
    /// Gannin: a menu of what can start in a tab of its own.
    fn new_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.new_menu_open;
        let item = |id: &'static str, label: &'static str, keys: Option<&'static str>, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .mx_1()
                .px_2()
                .py_1()
                .rounded_md()
                .flex()
                .flex_row()
                .justify_between()
                .gap_4()
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .child(label)
                .when_some(keys, |d, keys| d.child(div().text_color(theme.tertiary).child(keys)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.new_menu_open = false;
                    run(this, window, cx);
                    cx.notify();
                }))
        };
        div()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .px_1()
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("new-tab")
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(theme.secondary)
                    .when(open, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.new_menu_open = !this.new_menu_open;
                        cx.notify();
                    }))
                    .child("+"),
            )
            .when(open, |d| {
                d.child(
                    deferred(
                        anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                            div()
                                .id("new-menu")
                                .occlude()
                                .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    this.new_menu_open = false;
                                    cx.notify();
                                }))
                                .mt(px(28.))
                                .w(px(220.))
                                .py_1()
                                .flex()
                                .flex_col()
                                .bg(theme.popover)
                                .border_1()
                                .border_color(theme.border)
                                .rounded_lg()
                                .shadow_lg()
                                .child(item("new-menu-claude", "New Claude Code", None, |this, window, cx| this.new_session(Kind::Claude, window, cx)))
                                .child(item("new-menu-agy", "New Antigravity", None, |this, window, cx| this.new_session(Kind::Agy, window, cx)))
                                .child(item("new-menu-terminal", "New Terminal", Some("⌃`"), |this, window, cx| this.new_session(Kind::Shell, window, cx)))
                                .child(div().my_1().h(px(1.)).bg(theme.border))
                                .child(item("new-menu-ask", "New Ask", None, |this, window, cx| this.open_form(crate::launch::Flow::Ask, None, window, cx)))
                                .child(item("new-menu-quick", "Quick Change", None, |this, window, cx| {
                                    this.open_form(crate::launch::Flow::QuickChange, None, window, cx)
                                }))
                                .child(item("new-menu-plan", "New Initiative, Epic or Issue", None, |this, window, cx| this.open_form(crate::launch::Flow::Plan, None, window, cx)))
                                .child(item("new-menu-issue", "New Issue", None, |this, window, cx| this.open_new_issue(None, window, cx)))
                                .child(item("new-menu-map", "Map the System", None, |this, window, cx| this.map_system(window, cx)))
                                .child(div().my_1().h(px(1.)).bg(theme.border))
                                .child(item("new-menu-review", "Review a Pull Request", None, |this, window, cx| this.open_pr_picker(window, cx)))
                                .child(div().my_1().h(px(1.)).bg(theme.border))
                                .child(item("new-menu-window", "New Window", Some("⇧⌘N"), |this, _, cx| this.new_window(cx))),
                        ),
                    )
                    .with_priority(2),
                )
            })
    }

    /// The tabs showing, across the bar or (`vertical`) down the column.
    fn tabs(&self, vertical: bool, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // The tabs showing, in order: those of the kind picked, grouped by
        // kind with its icon between groups when asked.
        let mut order: Vec<usize> = (0..self.tabs.len()).filter(|&i| self.tab_shows(&self.tabs[i], cx)).collect();
        if self.group_tabs {
            order.sort_by_key(|&i| self.tab_kind(&self.tabs[i], cx) as u8);
        }
        let mut elements: Vec<AnyElement> = Vec::new();
        let mut last: Option<TabKind> = None;
        for index in order {
            let kind = self.tab_kind(&self.tabs[index], cx);
            let grouped = self.group_tabs && self.tab_filter.is_none() && self.tab_query(cx).is_empty();
            let collapsed = grouped && self.collapsed_kinds.contains(&kind);
            if grouped && last != Some(kind) {
                // The group's heading folds its tabs away, or back.
                let count = self.tabs.iter().filter(|t| self.tab_kind(t, cx) == kind).count();
                let needs = collapsed && self.tabs.iter().any(|t| self.tab_kind(t, cx) == kind && self.tab_needs_you(t, cx));
                elements.push(
                    div()
                        .id(SharedString::from(format!("tab-group-{}", kind.title())))
                        .flex_none()
                        .map(|d| if vertical { d.w_full().h(px(26.)).border_b_1() } else { d.h_full().border_r_1() })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .border_color(theme.border)
                        .bg(theme.tile)
                        .text_xs()
                        .text_color(theme.tertiary)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.row_selected))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.collapsed_kinds.remove(&kind) {
                                this.collapsed_kinds.insert(kind);
                            }
                            cx.notify();
                        }))
                        .child(div().child(if collapsed { "▸" } else { "▾" }))
                        .child(gpui::svg().path(kind.icon()).size(px(12.)).text_color(theme.tertiary))
                        .child(kind.title())
                        .when(collapsed, |d| d.child(div().text_color(theme.secondary).child(count.to_string())))
                        .when(needs, |d| d.child(div().size(px(7.)).rounded_full().bg(gpui::rgb(0xFF9F0A))))
                        .into_any_element(),
                );
            }
            last = Some(kind);
            // A folded group still shows the tab that's open.
            if !collapsed || index == self.active {
                elements.push(self.tab_element(index, vertical, theme, cx).into_any_element());
            }
        }
        if vertical {
            div().id("tabs").flex_1().min_h_0().w_full().flex().flex_col().overflow_y_scroll().children(elements)
        } else {
            div().id("tabs").flex_1().min_w_0().h_full().flex().flex_row().overflow_x_scroll().children(elements)
        }
    }

    /// Next or previous among the tabs showing, in the order they show.
    fn step_tab(&mut self, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        let mut order: Vec<usize> = (0..self.tabs.len()).filter(|&i| self.tab_shows(&self.tabs[i], cx)).collect();
        if self.group_tabs {
            order.sort_by_key(|&i| self.tab_kind(&self.tabs[i], cx) as u8);
            // Tabs in a folded group are skipped, but for the one open.
            if self.tab_filter.is_none() {
                order.retain(|&i| i == self.active || !self.collapsed_kinds.contains(&self.tab_kind(&self.tabs[i], cx)));
            }
        }
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|&i| i == self.active).unwrap_or(0) as i32;
        let next = (at + by).rem_euclid(order.len() as i32) as usize;
        self.activate(order[next], window, cx);
    }

    fn tab_element(&self, index: usize, vertical: bool, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
                let tab = &self.tabs[index];
                let (icon, tint) = (self.tab_icon(tab, cx), self.tab_tint(tab, theme, cx));
                let working = self.tab_signal(tab, cx) == TabSignal::Working;
                // A review whose PR is merged: GitHub's merge mark, in its
                // purple, in place of the eye (a working one still glows).
                let merged = matches!(tab.nav, Nav::Session(session) if self.session(session, cx).is_some_and(|p| p.read(cx).merged));
                let (icon, icon_tint) = if merged { (crate::icons::MERGE, theme.slot(6)) } else { (icon, tint) };
                // Filtered to one kind, the tabs need no icon to tell them
                // apart; a session's state still colours its name.
                let filtered = self.tab_filter.is_some();
                let (id, page) = (tab.id, tab.page.clone());
                let session_tint = matches!(tab.nav, Nav::Session(_)).then_some(tint);
                let active = index == self.active;
                let label = self.tab_name(tab, cx);
                let elsewhere = self.runs_elsewhere(tab, cx);
                let outcome = match tab.nav {
                    Nav::Session(session) => self.session(session, cx).and_then(|p| p.read(cx).outcome),
                    _ => None,
                };
                let new_commits = match tab.nav {
                    Nav::Session(session) => self.session(session, cx).map(|p| p.read(cx).new_commits).unwrap_or(0),
                    _ => 0,
                };
                let landing = theme.row_selected;
                let pinned = self.is_pinned(tab, cx);
                div()
                    .id(("tab", index))
                    .group(SharedString::from(format!("tab-{id}")))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    // A row of the column, or a tab across the bar.
                    .map(|d| if vertical { d.flex_none().w_full().h(px(30.)).border_b_1() } else { d.h_full().border_r_1() })
                    .border_color(theme.border)
                    .cursor_pointer()
                    .text_color(match session_tint.filter(|_| filtered) {
                        Some(tint) => tint,
                        None if active => theme.fg,
                        None => theme.secondary,
                    })
                    .when(active, |d| d.bg(theme.bg))
                    // A double click renames; a single one switches.
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            this.start_rename(id, window, cx);
                        } else {
                            this.activate(index, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.start_rename(id, window, cx);
                        }),
                    )
                    // Drag a tab onto another to move it there.
                    .on_drag(DraggedTab(index, label.clone()), |dragged, _, _, cx| cx.new(|_| ColumnDrag(dragged.1.clone())))
                    .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(landing))
                    .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| this.move_tab(dragged.0, index, cx)))
                    // While Message is open, a Claude Code session's tab
                    // has a checkbox for whether it gets the message.
                    .when_some(
                        self.broadcast.as_ref().and_then(|b| match tab.nav {
                            Nav::Session(session) if self.messageable(session, cx) => Some((session, b.picked.contains(&session))),
                            _ => None,
                        }),
                        |d, (session, on)| {
                            d.child(
                                div()
                                    .id(("broadcast-pick", index))
                                    .flex_none()
                                    .size(px(14.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(if on { theme.selected } else { theme.secondary })
                                    .when(on, |d| d.bg(theme.selected))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(theme.on_selected)
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(b) = this.broadcast.as_mut() {
                                            if !b.picked.remove(&session) {
                                                b.picked.insert(session);
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child(if on { "✓" } else { "" }),
                            )
                        },
                    )
                    .when(!filtered, |d| {
                        let svg = gpui::svg().path(icon).size(px(14.)).flex_none().text_color(icon_tint);
                        if working {
                            // Working: glows slowly from grey to white and back.
                            use gpui::{Animation, AnimationExt};
                            d.child(svg.with_animation(SharedString::from(format!("tab-working-{id}")), Animation::new(std::time::Duration::from_millis(1800)).repeat(), move |svg, delta| {
                                let glow = (1. - (delta * std::f32::consts::TAU).cos()) / 2.;
                                svg.text_color(icon_tint.opacity(0.35 + 0.65 * glow))
                            }))
                        } else {
                            d.child(svg)
                        }
                    })
                    .map(|d| match &self.renaming {
                        Some((renamed, field)) if *renamed == id => d.child(
                            div()
                                .id(("rename-tab", index))
                                .capture_key_down(cx.listener(Self::rename_key))
                                // Clicks in the field place the cursor, not
                                // switch or drag the tab.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .map(|d| if vertical { d.flex_1().min_w_0() } else { d.w(px(180.)) })
                                .px_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.selected)
                                .bg(theme.bg)
                                .child(field.clone()),
                        ),
                        // Down the column the name takes the width, the close at the end.
                        _ => d.child(div().map(|d| if vertical { d.flex_1().min_w_0() } else { d.max_w(px(220.)) }).truncate().child(label.clone())),
                    })
                    // A session that runs somewhere other than the window's
                    // folder (one started before it, or in another window)
                    // says where.
                    // The icon alone; its place's name on hover.
                    .when_some(elsewhere, |d, (icon, place)| {
                        let tip = format!("Runs on {place}");
                        d.child(
                            div()
                                .id(("tab-place", index))
                                .flex_none()
                                .child(gpui::svg().path(icon).size(px(11.)).text_color(theme.tertiary))
                                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into()),
                        )
                    })
                    .when_some(match &page {
                        _ if self.renaming.as_ref().is_some_and(|(r, _)| *r == id) => None,
                        Page::Issues(page) => page.read(cx).tab_count(),
                        Page::Prs(page) => page.read(cx).tab_count(),
                        Page::Harness(page) => page.read(cx).tab_count(),
                        _ => None,
                    }, |d, count| {
                        d.child(div().text_xs().text_color(theme.secondary).child(count))
                    })
                    // A review's PR has new commits since it: the count,
                    // before the review's own badge.
                    .when(new_commits > 0 && self.renaming.as_ref().is_none_or(|(r, _)| *r != id), |d| {
                        let tip = format!("{new_commits} new commit{} since the review", if new_commits == 1 { "" } else { "s" });
                        d.child(
                            div()
                                .id(("tab-commits", index))
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_0p5()
                                .text_xs()
                                .text_color(theme.orange())
                                .child(gpui::svg().path(crate::icons::COMMIT).size(px(12.)).text_color(theme.orange()))
                                .child(new_commits.to_string())
                                .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into()),
                        )
                    })
                    // Approved (a review you posted, or every PR of the
                    // work), every PR merged, or changes requested.
                    .when_some(outcome, |d, outcome| {
                        d.child(match outcome {
                            crate::session::Outcome::Approved => crate::prs::tick_badge_sized(theme.good(), 11.).into_any_element(),
                            crate::session::Outcome::Merged => gpui::svg().path(crate::icons::MERGE).size(px(13.)).flex_none().text_color(theme.slot(6)).into_any_element(),
                            crate::session::Outcome::ChangesRequested => crate::prs::icon_badge("icons/close.svg", theme.critical(), 11.).into_any_element(),
                        })
                    })
                    // Pinned, a pin in place of the close button, which
                    // unpins; otherwise a pin shows on hover beside it,
                    // laid over the count or badge so it takes no room
                    // while hidden.
                    .child({
                        let group = SharedString::from(format!("tab-{id}"));
                        let under = if active { theme.bg } else { theme.sidebar };
                        div()
                            .id(("pin-tab", index))
                            .flex_none()
                            .px_0p5()
                            .rounded_sm()
                            .when(!pinned, |d| d.absolute().right(px(26.)).py_0p5().bg(under).invisible().group_hover(group, |s| s.visible()))
                            .hover(|s| s.bg(theme.row_selected))
                            .child(gpui::svg().path("icons/pin.svg").size(px(11.)).text_color(if pinned { theme.secondary } else { theme.tertiary }))
                            .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(if pinned { "Unpin".into() } else { "Pin, so it can't be closed".into() })).into())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle_pin(index, cx);
                            }))
                    })
                    .when(!pinned, |d| {
                        d.child(
                            div()
                                .id(("close-tab", index))
                                .px_1()
                                .rounded_sm()
                                .text_color(theme.tertiary)
                                .hover(|s| s.bg(theme.row_selected))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(index, window, cx);
                                }))
                                .child("×"),
                        )
                    })
    }

    fn tab_status_of(&self, tab: &Tab, cx: &App) -> TabStatus {
        match tab.nav {
            Nav::Session(id) if self.session(id, cx).is_some_and(|p| p.read(cx).state == State::Ended) => TabStatus::Stopped,
            _ => TabStatus::Active,
        }
    }

    /// The search, without a leading `#`.
    fn tab_query(&self, cx: &App) -> String {
        self.tab_search.read(cx).text(cx).trim().trim_start_matches('#').trim().to_lowercase()
    }

    /// The PRs a session opened, from its hook file, read again when the
    /// copy held is a few seconds old.
    fn session_pr_numbers(&self, launch: &crate::launch::Launch) -> Vec<i64> {
        let mut cache = self.session_prs.borrow_mut();
        if let Some((at, numbers)) = cache.get(&launch.id) {
            if at.elapsed() < std::time::Duration::from_secs(3) {
                return numbers.clone();
            }
        }
        let numbers: Vec<i64> = launch
            .pull_requests()
            .iter()
            .filter_map(|url| url.trim().trim_end_matches('/').rsplit_once("/pull/").and_then(|(_, n)| n.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()))
            .collect();
        cache.insert(launch.id.clone(), (std::time::Instant::now(), numbers.clone()));
        numbers
    }

    /// Whether a tab answers the search: a number finds the sessions whose
    /// subject (a review's PR, a work session's issue) or opened PRs have
    /// it; words match a tab's name and a session's subject.
    fn tab_matches_search(&self, tab: &Tab, cx: &App) -> bool {
        let query = self.tab_query(cx);
        if query.is_empty() || Self::takes_filter(tab) {
            return true;
        }
        let launch = match tab.nav {
            Nav::Session(id) => self.session(id, cx).and_then(|p| p.read(cx).launch.clone()),
            _ => None,
        };
        if let Ok(number) = query.parse::<i64>() {
            let Some(launch) = launch else { return false };
            return launch.subject.as_ref().is_some_and(|s| s.number == number) || self.session_pr_numbers(&launch).contains(&number);
        }
        self.tab_name(tab, cx).to_lowercase().contains(&query)
            || launch.and_then(|l| l.subject).is_some_and(|s| s.title.to_lowercase().contains(&query) || s.repo.to_lowercase().contains(&query))
    }

    /// Whether the tab bar shows a tab, under its kind and status filters
    /// and the search.
    fn tab_shows(&self, tab: &Tab, cx: &App) -> bool {
        self.tab_filter.is_none_or(|k| self.tab_kind(tab, cx) == k) && self.tab_status.is_none_or(|s| self.tab_status_of(tab, cx) == s) && self.tab_matches_search(tab, cx)
    }

    /// The tab bar's search, after its filter menu; `fill` (the tab column)
    /// takes the rest of the row.
    fn tab_search_box(&self, fill: bool, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = !self.tab_query(cx).is_empty();
        let found = searching.then(|| self.tabs.iter().filter(|t| self.tab_shows(t, cx)).count());
        div()
            .map(|d| if fill { d.w_full() } else { d.flex_none() })
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .map(|d| if fill { d.flex_1().min_w_0() } else { d.w(px(if searching { 240. } else { 168. })) })
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .border_1()
                    .border_color(if searching { theme.selected } else { theme.border })
                    .bg(theme.bg)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                cx.stop_propagation();
                                this.tab_search.update(cx, |e, cx| e.set_text("", window, cx));
                                this.focus_current(window, cx);
                            }
                            // Enter opens the first tab found.
                            "enter" => {
                                cx.stop_propagation();
                                if let Some(first) = (0..this.tabs.len()).find(|&i| this.tab_shows(&this.tabs[i], cx)) {
                                    this.activate(first, window, cx);
                                }
                            }
                            _ => {}
                        }
                    }))
                    .child(self.tab_search.clone()),
            )
            .when_some(found, |d, found| {
                d.child(div().text_xs().text_color(if found == 0 { theme.critical() } else { theme.tertiary }).child(if found == 0 { "None".to_string() } else { found.to_string() }))
                    .child(
                        div()
                            .id("tab-search-clear")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.secondary)
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.tab_search.update(cx, |e, cx| e.set_text("", window, cx));
                                cx.notify();
                            }))
                            .child("×"),
                    )
            })
    }

    /// Where a session tab's session runs, when that isn't where the
    /// window's folder is: its icon and the place's name.
    fn runs_elsewhere(&self, tab: &Tab, cx: &App) -> Option<(&'static str, String)> {
        let Nav::Session(id) = tab.nav else { return None };
        let launch = self.session(id, cx)?.read(cx).launch.as_ref()?;
        let window_server = self.folder.as_ref().and_then(|f| f.location.server.as_ref()).map(|s| s.key());
        if launch.server.as_ref().map(|s| s.key()) == window_server {
            return None;
        }
        Some(match &launch.server {
            Some(server) => ("icons/server.svg", server.name()),
            None => ("icons/screen.svg", "this Mac".into()),
        })
    }

    /// What kind of tab it is, for its icon and the tab bar's filter.
    fn tab_kind(&self, tab: &Tab, cx: &App) -> TabKind {
        use crate::launch::Flow;
        match tab.nav {
            Nav::Session(id) => match self.session(id, cx).and_then(|p| p.read(cx).launch.as_ref().map(|l| l.flow)) {
                Some(Flow::Review) => TabKind::Prs,
                Some(Flow::Work) | Some(Flow::QuickChange) => TabKind::Work,
                Some(Flow::Plan) => TabKind::Plans,
                _ => TabKind::Asks,
            },
            Nav::Pull(_) => TabKind::Prs,
            _ => TabKind::Pages,
        }
    }

    /// A tab's own icon: its page's, or its session's kind.
    fn tab_icon(&self, tab: &Tab, cx: &App) -> &'static str {
        match tab.nav {
            Nav::Session(id) => match self.session(id, cx).map(|p| p.read(cx)) {
                // A review shows as its PR does, with the eye for claude reading it.
                Some(page) if page.launch.as_ref().is_some_and(|l| l.flow == crate::launch::Flow::Review) => "icons/eye.svg",
                Some(page) if page.launch.is_some() => self.tab_kind(tab, cx).icon(),
                Some(page) if page.kind == Kind::Shell => "icons/terminal.svg",
                _ => "icons/sparkle.svg",
            },
            nav => nav_icon(nav),
        }
    }

    /// The icon's colour, in place of a dot: a session's state (working,
    /// needs you, your turn, ended), a review's verdict once it's in and
    /// claude's waiting; a page's is plain.
    /// What a tab's icon says, and only this: whether claude is working,
    /// and whether it wants you. Outcomes (a verdict, a PR's state) are on
    /// the page, not the icon.
    fn tab_signal(&self, tab: &Tab, cx: &App) -> TabSignal {
        let Nav::Session(id) = tab.nav else { return TabSignal::Quiet };
        let Some(page) = self.session(id, cx).map(|p| p.read(cx)) else { return TabSignal::Quiet };
        let unseen = self.seen.get(&id).is_none_or(|at| *at < page.since);
        match page.state {
            State::Working => TabSignal::Working,
            // It can't go on without you, looked at or not.
            State::NeedsYou => TabSignal::Asking,
            State::YourTurn if unseen => TabSignal::Done,
            State::YourTurn => TabSignal::Quiet,
            State::Ended => TabSignal::Ended,
        }
    }

    /// The icon's colour for its signal (working is drawn glowing, from
    /// white).
    fn tab_tint(&self, tab: &Tab, theme: &Theme, cx: &App) -> gpui::Hsla {
        match self.tab_signal(tab, cx) {
            TabSignal::Working => theme.fg,
            TabSignal::Asking => theme.orange(),
            TabSignal::Done => theme.selected,
            TabSignal::Quiet => theme.secondary,
            TabSignal::Ended => theme.tertiary,
        }
    }

    /// Whether a tab's session is waiting on the person.
    fn tab_needs_you(&self, tab: &Tab, cx: &App) -> bool {
        matches!(tab.nav, Nav::Session(id) if self.session(id, cx).is_some_and(|p| p.read(cx).state == State::NeedsYou))
    }

    /// At the left of the tab bar: which kind of tab shows, and grouping.
    fn tab_filter_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.tab_filter_open;
        let counts: Vec<(TabKind, usize, bool)> = TabKind::ALL
            .into_iter()
            .map(|k| {
                let of: Vec<&Tab> = self.tabs.iter().filter(|t| self.tab_kind(t, cx) == k).collect();
                (k, of.len(), of.iter().any(|t| self.tab_needs_you(t, cx)))
            })
            .filter(|(_, n, _)| *n > 0)
            .collect();
        // A tab hidden by the filter that needs the person shows on the button.
        let hidden_needs = self.tabs.iter().any(|t| !self.tab_shows(t, cx) && self.tab_needs_you(t, cx));
        let orange: gpui::Hsla = gpui::rgb(0xFF9F0A).into();
        let row = |id: SharedString, icon: Option<&'static str>, label: String, count: Option<usize>, needs: bool, on: bool| {
            div()
                .id(id)
                .mx_1()
                .px_2()
                .py_1()
                .rounded_md()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .child(div().w(px(12.)).text_color(theme.selected).child(if on { "✓" } else { "" }))
                .when_some(icon, |d, icon| d.child(gpui::svg().path(icon).size(px(14.)).text_color(theme.secondary)))
                .child(div().flex_1().child(label))
                .when(needs, |d| d.child(div().size(px(7.)).rounded_full().bg(orange)))
                .when_some(count, |d, n| d.child(div().text_xs().text_color(theme.tertiary).child(n.to_string())))
        };
        let label = match (self.tab_filter, self.tab_status) {
            (Some(kind), Some(status)) => format!("{} · {}", kind.title(), status.title()),
            (Some(kind), None) => kind.title().to_string(),
            (None, Some(status)) => status.title().to_string(),
            (None, None) => "All".to_string(),
        };
        let narrowed = self.tab_filter.is_some() || self.tab_status.is_some();
        div()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .px_1()
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("tab-filter")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(if narrowed { theme.selected } else { theme.secondary })
                    .when(open, |d| d.bg(theme.row_selected))
                    .hover(|s| s.bg(theme.row_selected))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.tab_filter_open = !this.tab_filter_open;
                        cx.notify();
                    }))
                    .child(gpui::svg().path(self.tab_filter.map(|k| k.icon()).unwrap_or("icons/filter.svg")).size(px(14.)).text_color(if self.tab_filter.is_some() { theme.selected } else { theme.secondary }))
                    .child(label)
                    .when(hidden_needs, |d| d.child(div().size(px(7.)).rounded_full().bg(orange))),
            )
            .when(open, |d| {
                let mut menu = div()
                    .id("tab-filter-menu")
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.tab_filter_open = false;
                        cx.notify();
                    }))
                    .mt(px(28.))
                    .w(px(220.))
                    .py_1()
                    .flex()
                    .flex_col()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .shadow_lg()
                    .child(row("tab-filter-all".into(), None, "All".into(), Some(self.tabs.len()), false, self.tab_filter.is_none()).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.tab_filter = None;
                        this.tab_status = None;
                        this.tab_filter_open = false;
                        cx.notify();
                    })));
                for (kind, count, needs) in counts {
                    menu = menu.child(
                        row(SharedString::from(format!("tab-filter-{}", kind.title())), Some(kind.icon()), kind.title().into(), Some(count), needs, self.tab_filter == Some(kind)).on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.tab_filter = Some(kind);
                                this.tab_filter_open = false;
                                // Show one of that kind if the tab showing isn't.
                                if this.tabs.get(this.active).is_none_or(|t| this.tab_kind(t, cx) != kind) {
                                    if let Some(first) = this.tabs.iter().position(|t| this.tab_kind(t, cx) == kind) {
                                        this.activate(first, window, cx);
                                    }
                                }
                                cx.notify();
                            },
                        )),
                    );
                }
                // Active or stopped, alongside the kind.
                menu = menu.child(div().my_1().h(px(1.)).bg(theme.border));
                for status in [TabStatus::Active, TabStatus::Stopped] {
                    let count = self.tabs.iter().filter(|t| self.tab_status_of(t, cx) == status).count();
                    let on = self.tab_status == Some(status);
                    menu = menu.child(row(SharedString::from(format!("tab-status-{}", status.title())), None, status.title().into(), Some(count), false, on).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.tab_status = if on { None } else { Some(status) };
                            this.tab_filter_open = false;
                            if let Some(status) = this.tab_status {
                                if this.tabs.get(this.active).is_none_or(|t| this.tab_status_of(t, cx) != status) {
                                    if let Some(first) = (0..this.tabs.len()).find(|&i| this.tab_shows(&this.tabs[i], cx)) {
                                        this.activate(first, window, cx);
                                    }
                                }
                            }
                            cx.notify();
                        },
                    )));
                }
                let grouped = self.group_tabs;
                menu = menu.child(div().my_1().h(px(1.)).bg(theme.border)).child(row("tab-group".into(), None, "Group by kind".into(), None, false, grouped).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.group_tabs = !grouped;
                        this.tab_filter_open = false;
                        cx.notify();
                    },
                )));
                d.child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(2))
            })
    }

    fn page(&self, theme: &Theme, cx: &App) -> AnyElement {
        match self.current() {
            Some(Nav::Session(id)) => match self.session(id, cx) {
                Some(page) => page.clone().into_any_element(),
                None => div().into_any_element(),
            },
            _ if !matches!(self.current_page(), Page::None) => match self.current_page() {
                Page::Issues(page) => page.into_any_element(),
                Page::Prs(page) => page.into_any_element(),
                Page::Ci(page) => page.into_any_element(),
                Page::Scorecard(page) => page.into_any_element(),
                Page::Activity(page) => page.into_any_element(),
                Page::Harness(page) => page.into_any_element(),
                Page::HarnessFiles(page) => page.into_any_element(),
                Page::ReviewPreview(page) => page.into_any_element(),
                Page::SchedulePreview(page) => page.into_any_element(),
                Page::WorkflowsPreview(page) => page.into_any_element(),
                Page::Blueprints(page) => page.into_any_element(),
                Page::Planning(page) => page.into_any_element(),
                Page::AgentMetrics(page) => page.into_any_element(),
                Page::Releases(page) => page.into_any_element(),
                Page::Settings(page) => page.into_any_element(),
                Page::Scans(page) => page.into_any_element(),
                Page::Sbom(page) => page.into_any_element(),
                Page::Pull(page) => page.into_any_element(),
                Page::None => div().into_any_element(),
            },
            Some(nav) => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(nav.title()))
                .child(
                    div()
                        .text_color(theme.secondary)
                        .child("Not built yet."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.tertiary)
                        .child("Command-click a sidebar row to open it in a new tab."),
                )
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.tertiary)
                .child("No page open. Pick one in the sidebar.")
                .into_any_element(),
        }
    }

    // MARK: Inspector

    fn inspector(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = match &self.inspector {
            Some(Inspected::Repo(repo)) => {
                let stat = |label: &'static str, value: String| {
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .py_1()
                        .border_b_1()
                        .border_color(theme.grid)
                        .child(div().text_color(theme.secondary).child(label))
                        .child(value)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(repo.short_name.clone()))
                            .child(div().text_xs().text_color(theme.secondary).child(repo.repo.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(stat("Run time", compact_duration(repo.current.run_time)))
                            .child(stat("Share of the org", percent(Some(repo.share))))
                            .child(stat("Runs", repo.current.runs.to_string()))
                            .child(stat("Failure rate", percent(repo.current.counts.failure_rate())))
                            .child(stat("Median", duration_or_dash(repo.current.duration.median)))
                            .child(stat("p90", duration_or_dash(repo.current.duration.p90))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(theme.secondary).child("Run time by week"))
                            .child(spark_bars(&repo.weeks.iter().map(|w| w.run_time).collect::<Vec<_>>(), theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(theme.secondary).child("Durations"))
                            .child(histogram_cell(&repo.histogram, theme)),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        div()
            .relative()
            .w(px(self.inspector_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .bg(theme.sidebar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_1().text_color(theme.secondary).child("Repository"))
                    .child(
                        div()
                            .id("close-inspector")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(theme.tertiary)
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.inspector_open = false;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(div().id("inspector-body").flex_1().min_h_0().overflow_y_scroll().p_3().child(body))
            .child(self.resize_handle("resize-inspector", Edge::Inspector, cx))
    }

    /// An issue as `IssueWindow` shows it: the title and headline facts
    /// across the top; the timeline, board history, linked pull requests,
    /// description, comments, parent and sub-issues on the left; and the
    /// assignees and board fields on the right.
    fn issue_page(&self, drawer: &Drawer, item: &IssueDrawer, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let issue = &item.issue;
        let seq = drawer.seq;
        let now = Utc::now();
        let timing = detail::timing(issue, &self.workflow, now);
        let text: Option<&IssueText> = drawer.text.as_ref().and_then(|t| t.as_deref());
        let date = |t: DateTime<Utc>| t.with_timezone(&Local).format("%-d %b %Y").to_string();

        // Headline facts, as `IssueWindow.header`.
        let fact = |label: &str, value: String| {
            div()
                .min_w(px(140.))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_xs().text_color(theme.secondary).child(label.to_string()))
                .child(value)
        };
        let percent = |v: f64| format!("{:.0}%", v * 100.0);
        let mut facts = vec![fact("Created", date(issue.created_at))];
        if let Some(author) = &issue.author_login {
            facts.push(fact("Opened by", author.clone()));
        }
        if let Some(closed) = issue.closed_at {
            facts.push(fact(if issue.not_planned { "Closed, not planned" } else { "Closed" }, date(closed)));
        }
        if !issue.assignee_logins.is_empty() {
            facts.push(fact("Assignees", issue.assignee_logins.join(", ")));
        }
        if let Some(kind) = &issue.issue_type {
            facts.push(fact("Type", kind.clone()));
        }
        facts.push(fact(
            "In progress",
            timing
                .cycle
                .map(|c| format!("{}{}", compact_duration(c), if timing.in_progress { " so far" } else { "" }))
                .unwrap_or_else(|| "Not started".into()),
        ));
        if let Some(lead) = timing.lead {
            facts.push(fact("Lead time", compact_duration(lead)));
        }
        if let Some(flow) = timing.flow {
            facts.push(fact("Flow efficiency", percent(flow)));
        }
        if let Some(creep) = timing.scope_creep {
            facts.push(fact("Scope creep", format!("{} of {}", percent(creep), issue.sub_issues_added_at.len())));
        }
        match issue.reopened_at.len() {
            0 => {}
            1 => facts.push(fact("Reopened", "Once".into())),
            n => facts.push(fact("Reopened", format!("{n} times"))),
        }

        let url = issue.url.clone();
        let header = div()
            .flex()
            .flex_col()
            .gap_3()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(issue.title.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(("issue-link", seq))
                            .text_color(theme.selected)
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                            .child(format!("{}#{}", issue.repo, issue.number)),
                    )
                    .child(match (issue.is_open(), issue.not_planned) {
                        (true, _) => pill("Open", theme.good()),
                        (false, true) => pill("Not planned", theme.secondary),
                        (false, false) => pill("Completed", theme.slot(6)),
                    }),
            )
            .child(div().flex().flex_row().flex_wrap().gap_x_6().gap_y_3().children(facts))
            .when(!issue.labels.is_empty(), |d| {
                d.child(div().flex().flex_row().flex_wrap().gap_1p5().children(issue.labels.iter().zip(&issue.label_colors).map(
                    |(label, color)| {
                        let tint = color.as_deref().and_then(|hex| u32::from_str_radix(hex, 16).ok()).map(|hex| -> gpui::Hsla { gpui::rgb(hex).into() });
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .text_xs()
                            .bg(tint.map_or(theme.tile, |t| t.opacity(0.28)))
                            .when_some(tint, |d, t| d.border_1().border_color(t.opacity(0.6)))
                            .child(label.clone())
                    },
                )))
            });

        // The left column.
        let heading = |title: &str, count: Option<usize>| {
            div()
                .flex()
                .flex_row()
                .gap_1p5()
                .pb_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string())
                .when_some(count, |d, n| d.child(div().text_color(theme.secondary).font_weight(FontWeight::NORMAL).child(n.to_string())))
        };
        let quiet = |text: String| div().text_xs().text_color(theme.secondary).child(text);

        let days = detail::timeline(issue, text);
        let moments: usize = days.iter().map(|(_, m)| m.len()).sum();
        let mut moment_id = 0usize;
        let timeline = div().flex().flex_col().gap_2().child(heading("Timeline", Some(moments))).children(days.into_iter().map(|(day, moments)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(day.format("%a %-d %b %Y").to_string()))
                .children(moments.into_iter().map(|moment| {
                    moment_id += 1;
                    let link = moment.url.clone();
                    div()
                        .id(SharedString::from(format!("moment-{seq}-{moment_id}")))
                        .flex()
                        .flex_row()
                        .gap_2()
                        .when_some(link, |d, url| {
                            d.cursor_pointer().hover(|s| s.bg(theme.tile)).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                        })
                        .child(div().w(px(40.)).flex_none().text_xs().text_color(theme.secondary).child(moment.at.with_timezone(&Local).format("%H:%M").to_string()))
                        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(moment.who))
                        .child(div().flex_1().min_w_0().truncate().text_color(theme.secondary).child(moment.what))
                }))
        }));

        let changes: Vec<&crate::issues::StatusChange> = issue.status_changes.iter().filter(|c| self.workflow.counts(c)).collect();
        let board_status = (!changes.is_empty()).then(|| {
            div().flex().flex_col().gap_1().child(heading("Board status", Some(changes.len()))).children(changes.iter().map(|change| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(if self.workflow.is_in_progress(&change.status) { theme.blue() } else { theme.secondary.opacity(0.4) }),
                    )
                    .child(change.status.clone())
                    .when_some(change.project_title.clone(), |d, t| d.child(div().text_color(theme.secondary).child(t)))
                    .child(div().flex_1())
                    .child(quiet(change.at.with_timezone(&Local).format("%-d %b %Y, %H:%M").to_string()))
            }))
        });

        let pr_rows = |title: &str, prs: &[crate::issues::LinkedPr], key: &str, cx: &mut Context<Self>| {
            (!prs.is_empty()).then(|| {
                div().flex().flex_col().gap_1().child(heading(title, Some(prs.len()))).children(prs.iter().map(|pr| {
                    let url = pr.url.clone();
                    let (label, color) = if pr.merged_at.is_some() {
                        ("Merged", theme.slot(6))
                    } else if pr.state == "CLOSED" {
                        ("Closed", theme.critical())
                    } else {
                        ("Open", theme.good())
                    };
                    let (when, at) = match pr.activity_at.iter().max() {
                        Some(last) => ("active", *last),
                        None => ("opened", pr.created_at),
                    };
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id(SharedString::from(format!("{key}-{seq}-{}", pr.url)))
                                .text_color(theme.selected)
                                .cursor_pointer()
                                // Its drawer on top, from the PR cache or GitHub.
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| match ItemLink::from_url(&url, None, "") {
                                    Some(link) => this.open_item(link, cx),
                                    None => cx.open_url(&url),
                                }))
                                .child(pr.repo.as_ref().map_or(format!("#{}", pr.number), |r| format!("{r}#{}", pr.number))),
                        )
                        .child(pill(label, color))
                        .child(div().flex_1())
                        .child(quiet(format!("{when} {}", relative_date(at, now))))
                }))
            })
        };
        let linked = pr_rows("Linked pull requests", &issue.linked_prs, "linked", cx);
        let mentioned = pr_rows("Mentioned in pull requests", &issue.mentioned_prs, "mentioned", cx);

        let description = div().flex().flex_col().gap_1().child(heading("Description", None)).child(match &drawer.text {
            None => quiet("Loading".into()).into_any_element(),
            Some(None) => quiet("Not in Gannin's caches yet: open it in Gannin once, or on GitHub.".into()).into_any_element(),
            Some(Some(t)) if t.body.trim().is_empty() => div().text_color(theme.tertiary).child("No description").into_any_element(),
            Some(Some(t)) => self.text_card(&format!("description-{seq}"), None, None, None, &t.body, theme, cx),
        });

        let comments = text.map(|t| {
            let count = t.comment_count.unwrap_or(t.comments.len());
            let earlier = count.saturating_sub(t.comments.len());
            let issue_url = issue.url.clone();
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(heading("Comments", Some(count)))
                .when(earlier > 0, |d| {
                    d.child(
                        div()
                            .id(("earlier-comments", seq))
                            .text_color(theme.selected)
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&issue_url)))
                            .child(format!("{earlier} earlier comments on GitHub")),
                    )
                })
                .children(t.comments.iter().enumerate().map(|(i, comment)| {
                    self.text_card(&format!("comment-{seq}-{i}"), Some(&comment.author), comment.at, comment.url.clone(), &comment.body, theme, cx)
                }))
        });

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_6()
            .p_5()
            .child(timeline)
            .children(board_status)
            .children(linked)
            .children(mentioned)
            .child(description)
            .children(comments)
            .child(self.related(item, drawer.seq, theme, cx));

        // The right column, as `IssueWindow`'s form: assignees, then each
        // board's fields.
        let group = |title: String| div().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(title);
        let row = |name: &str, value: String| {
            div()
                .flex()
                .flex_row()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(theme.grid)
                .child(div().w(px(100.)).flex_none().text_color(theme.secondary).child(name.to_string()))
                .child(div().flex_1().min_w_0().child(value))
        };
        let right = div()
            .w(px(280.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_5()
            .p_4()
            .child(crate::note_editor::linked_section(&crate::links::Link::Issue { repo: issue.repo.clone(), number: issue.number as u64 }, Some(&self.linked_todo), theme, cx))
            .border_l_1()
            .border_color(theme.border)
            .child(div().flex().flex_col().child(group("Assignees".into())).map(|d| {
                if issue.assignees.is_empty() {
                    d.child(div().text_color(theme.tertiary).child("Nobody"))
                } else {
                    d.children(issue.assignees.iter().zip(&issue.assignee_logins).zip(&issue.assignee_avatars).map(|((name, login), url)| {
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .py_0p5()
                            .child(avatar(login, url.as_deref(), 20., theme, cx))
                            .child(name.clone())
                            .when(name != login, |d| d.child(div().text_color(theme.secondary).child(login.clone())))
                    }))
                }
            }))
            .children(issue.boards.iter().map(|(board, values)| {
                div().flex().flex_col().child(group(board.clone())).children(values.iter().map(|(name, value)| row(name, value.clone())))
            }))
            .when(issue.has_history && issue.boards.is_empty(), |d| d.child(div().text_color(theme.tertiary).child("Not on a board")))
            .when_some(issue.milestone.clone(), |d, m| d.child(div().flex().flex_col().child(group("Milestone".into())).child(m)));

        div().flex().flex_col().child(header).child(div().flex().flex_row().items_start().child(left).child(right))
    }

    /// A pull request as `PullRequestColumn` shows it: the title and
    /// headline facts; activity, linked issues, description and comments on
    /// the left; the people on the right.
    fn pr_page(&self, drawer: &Drawer, pr: &PrItem, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let seq = drawer.seq;
        let now = Utc::now();
        let date = |t: DateTime<Utc>| t.with_timezone(&Local).format("%-d %b %Y").to_string();
        let fact = |label: &str, value: String| {
            div()
                .min_w(px(140.))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_xs().text_color(theme.secondary).child(label.to_string()))
                .child(value)
        };
        let quiet = |text: String| div().text_xs().text_color(theme.secondary).child(text);
        let heading = |title: &str, count: Option<usize>| {
            div()
                .flex()
                .flex_row()
                .gap_1p5()
                .pb_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string())
                .when_some(count, |d, n| d.child(div().text_color(theme.secondary).font_weight(FontWeight::NORMAL).child(n.to_string())))
        };

        let mut facts = vec![fact("Status", pr.status_title().to_string())];
        if let Some(branch) = &pr.branch {
            facts.push(fact("Branch", branch.clone()));
        }
        if let Some(checks) = pr.checks {
            facts.push(fact("Checks", checks.title().into()));
        }
        if let (Some(a), Some(d)) = (pr.additions, pr.deletions) {
            let files = pr.files.map(|f| format!("{f} file{}, ", if f == 1 { "" } else { "s" })).unwrap_or_default();
            facts.push(fact("Size", format!("{files}+{a} −{d}")));
        }
        facts.push(fact("Opened", format!("{}{}", date(pr.created_at), pr.author.as_ref().map(|a| format!(" by {a}")).unwrap_or_default())));
        if let Some(first) = pr.first_commit_at {
            facts.push(fact("First commit", date(first)));
        }
        if let Some(ready) = pr.ready_at {
            facts.push(fact("Ready for review", date(ready)));
        }
        match pr.state {
            PrState::Merged => facts.push(fact(
                "Merged",
                format!("{}{}", pr.merged_at.map(date).unwrap_or_default(), pr.merged_by.as_ref().map(|m| format!(" by {m}")).unwrap_or_default()),
            )),
            PrState::Closed => facts.push(fact("Closed without merging", pr.closed_at.map(date).unwrap_or_default())),
            PrState::Open => {
                facts.push(fact("Updated", relative_date(pr.updated_at, now)));
                if let Some(commit) = pr.last_commit_at {
                    facts.push(fact("Last commit", relative_date(commit, now)));
                }
            }
        }

        let url = pr.url.clone();
        let header = div()
            .flex()
            .flex_col()
            .gap_3()
            .px_5()
            .py_4()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(pr.title.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(("pr-link", seq))
                            .text_color(theme.selected)
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                            .child(format!("{}#{}", pr.repo, pr.number)),
                    )
                    .child(crate::prs::state_pill(pr, theme))
                    .when_some(pr.standing.filter(|_| pr.state == PrState::Open), |d, standing| {
                        d.child(div().text_color(standing.color(theme)).child(standing.title()))
                    })
                    .when(pr.is_stale(now), |d| d.child(pill("Stale", theme.secondary))),
            )
            .child(div().flex().flex_row().flex_wrap().gap_x_6().gap_y_3().children(facts));

        // Activity: commits and reviews from the work log, newest first.
        enum Event<'a> {
            Commit(&'a crate::prs::Commit),
            Review(&'a crate::prs::Review),
        }
        let mut events: Vec<(DateTime<Utc>, Event)> = pr.commits.iter().map(|c| (c.authored_at, Event::Commit(c))).collect();
        events.extend(pr.reviews.iter().map(|r| (r.submitted_at, Event::Review(r))));
        events.sort_by(|a, b| b.0.cmp(&a.0));
        let activity = (!events.is_empty()).then(|| {
            div().flex().flex_col().gap_1().child(heading("Activity", Some(events.len()))).children(events.iter().enumerate().map(|(i, (at, event))| {
                let (tint, kind, who, what, link) = match event {
                    Event::Commit(c) => (
                        theme.blue(),
                        "Commit",
                        c.author.clone().unwrap_or_default(),
                        format!("{} · {} lines", c.message.lines().next().unwrap_or(""), c.additions + c.deletions),
                        c.url.clone(),
                    ),
                    Event::Review(r) => {
                        let (tint, kind) = match r.state.as_str() {
                            "APPROVED" => (theme.good(), "Approved"),
                            "CHANGES_REQUESTED" => (theme.orange(), "Changes requested"),
                            "DISMISSED" => (theme.secondary, "Dismissed"),
                            _ => (theme.secondary, "Commented"),
                        };
                        (tint, kind, r.author.clone(), String::new(), None)
                    }
                };
                div()
                    .id(SharedString::from(format!("pr-event-{seq}-{i}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_0p5()
                    .when_some(link, |d, url| d.cursor_pointer().hover(|s| s.bg(theme.tile)).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url))))
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(tint))
                    .child(div().flex_none().w(px(120.)).child(kind))
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(who))
                    .child(div().flex_1().min_w_0().truncate().text_color(theme.secondary).child(what))
                    .child(quiet(at.with_timezone(&Local).format("%-d %b, %H:%M").to_string()))
            }))
        });

        // Linked issues open on top, from the issue store when it has them.
        let linked = (!pr.linked.is_empty()).then(|| {
            div().flex().flex_col().gap_1().child(heading("Linked issues", Some(pr.linked.len()))).children(pr.linked.iter().enumerate().map(|(i, issue)| {
                let closed = issue.state.as_deref() == Some("CLOSED");
                let link = ItemLink { id: Some(issue.id.clone()).filter(|i| !i.is_empty()), repo: issue.repo.clone().unwrap_or_else(|| pr.repo.clone()), number: issue.number, title: issue.title.clone(), url: issue.url.clone(), pull: Some(false), open: Some(!closed) };
                div()
                    .id(SharedString::from(format!("pr-linked-{seq}-{i}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.tile))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_item(link.clone(), cx)))
                    .child(if closed { pill("Closed", theme.slot(6)) } else { pill("Open", theme.good()) })
                    .child(div().flex_1().truncate().child(issue.title.clone()))
                    .child(div().text_color(theme.secondary).child(match issue.repo.as_deref().filter(|r| *r != pr.repo) {
                        Some(repo) => format!("{}#{}", repo.rsplit('/').next().unwrap_or(repo), issue.number),
                        None => format!("#{}", issue.number),
                    }))
            }))
        });

        let text: Option<&IssueText> = drawer.text.as_ref().and_then(|t| t.as_deref());
        let description = div().flex().flex_col().gap_1().child(heading("Description", None)).child(match &drawer.text {
            None => quiet("Loading".into()).into_any_element(),
            Some(None) => quiet("Not in Gannin's caches yet: open it in Gannin once, or on GitHub.".into()).into_any_element(),
            Some(Some(t)) if t.body.trim().is_empty() => div().text_color(theme.tertiary).child("No description").into_any_element(),
            Some(Some(t)) => self.text_card(&format!("pr-description-{seq}"), None, None, None, &t.body, theme, cx),
        });
        let comments = text.filter(|t| !t.comments.is_empty()).map(|t| {
            let count = t.comment_count.unwrap_or(t.comments.len());
            div().flex().flex_col().gap_3().child(heading("Comments", Some(count))).children(t.comments.iter().enumerate().map(|(i, comment)| {
                self.text_card(&format!("pr-comment-{seq}-{i}"), Some(&comment.author), comment.at, comment.url.clone(), &comment.body, theme, cx)
            }))
        });

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_6()
            .p_5()
            .children(activity)
            .children(linked)
            .child(description)
            .children(comments);

        // The people, each with where they stand.
        let group = |title: &str| div().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child(title.to_string());
        let person = |login: &str, avatar_url: Option<&str>, name: Option<String>, note: Option<String>, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_0p5()
                .child(avatar(login, avatar_url, 20., theme, cx))
                .child(div().flex_1().min_w_0().truncate().child(name.unwrap_or_else(|| login.to_string())))
                .when_some(note, |d, note| d.child(div().text_xs().text_color(theme.secondary).child(note)))
        };
        let mut right = div().w(px(280.)).flex_none().flex().flex_col().gap_5().p_4().border_l_1().border_color(theme.border);
        // Your notes and todos first, then what it relates to, as on the PR's page.
        right = right.child(crate::note_editor::linked_section(&crate::links::Link::Pr { repo: pr.repo.clone(), number: pr.number as u64 }, Some(&self.linked_todo), theme, cx));
        if let Some(related) = drawer.related.clone() {
            right = right.child(related);
        }
        if let Some(login) = &pr.author {
            right = right.child(
                div().flex().flex_col().child(group("Author")).child(person(login, pr.author_avatar.as_deref(), pr.author_name.clone(), pr.author_is_bot.then(|| "bot".into()), cx)),
            );
        }
        let mut assignees = div().flex().flex_col().child(group("Assignees"));
        if pr.assignees.is_empty() {
            assignees = assignees.child(div().text_color(theme.tertiary).child("Nobody"));
        }
        for (login, url) in &pr.assignees {
            assignees = assignees.child(person(login, url.as_deref(), None, None, cx));
        }
        let mut reviewers = div().flex().flex_col().child(group("Reviewers"));
        if pr.reviewers.is_empty() {
            reviewers = reviewers.child(div().text_color(theme.tertiary).child("Nobody asked yet"));
        }
        for reviewer in &pr.reviewers {
            reviewers = reviewers.child(person(&reviewer.login, reviewer.avatar.as_deref(), reviewer.name.clone(), Some(reviewer.standing().into()), cx));
        }
        right = right.child(assignees).child(reviewers);

        div().flex().flex_col().child(header).child(div().flex().flex_row().items_start().child(left).child(right))
    }

    /// A description or comment in a box, as GitHub draws them: who and
    /// when along the top (a link to it on GitHub when there is one), then
    /// the text as GitHub shows it, callouts boxed and <details> folded.
    #[allow(clippy::too_many_arguments)]
    fn text_card(&self, id: &str, author: Option<&str>, at: Option<chrono::DateTime<chrono::Utc>>, url: Option<String>, body: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = crate::markdown::github(id, body, theme, &self.open_details, |this: &mut Self, key| {
            if !this.open_details.remove(&key) {
                this.open_details.insert(key);
            }
        }, cx);
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .when(author.is_some() || at.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .bg(theme.tile)
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .when_some(author, |d, who| d.child(div().font_weight(FontWeight::MEDIUM).child(who.to_string())))
                        .when_some(at, |d, at| d.child(div().text_color(theme.secondary).child(relative_date(at, chrono::Utc::now()))))
                        .child(div().flex_1())
                        .when_some(url, |d, url| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("{id}-link")))
                                    .text_xs()
                                    .text_color(theme.selected)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                                    .child("Open on GitHub"),
                            )
                        }),
                )
            })
            .child(div().p_3().child(text))
            .into_any_element()
    }

    /// A harness document: its title, status, date and path; what it's
    /// about; its front matter as facts; and its text.
    fn doc_page(&self, drawer: &Drawer, doc: &crate::harness::Doc, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let seq = drawer.seq;
        let quiet = |text: String| div().text_xs().text_color(theme.secondary).child(text);
        let fact = |label: &str, value: String| {
            div()
                .min_w(px(140.))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_xs().text_color(theme.secondary).child(label.to_string()))
                .child(value)
        };
        let mut facts = Vec::new();
        if let Some(status) = &doc.status {
            facts.push(fact("Status", crate::harness::status_label(Some(status))));
        }
        if let Some(date) = doc.date {
            facts.push(fact("Date", date.format("%-d %b %Y").to_string()));
        }
        if let Some(area) = &doc.area {
            facts.push(fact("Area", area.clone()));
        }
        if doc.tasks > 0 {
            facts.push(
                div()
                    .min_w(px(140.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_xs().text_color(theme.secondary).child("Tasks"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(crate::charts::progress_ring(doc.tasks_done, doc.tasks, 16., theme))
                            .child(format!("{} of {} done", doc.tasks_done, doc.tasks)),
                    ),
            );
        }
        for (key, value) in doc.front_matter.iter().filter(|(k, _)| !matches!(k.as_str(), "domains" | "issues" | "date")) {
            let label = key.replace(['_', '-'], " ");
            let label = format!("{}{}", label.get(..1).unwrap_or("").to_uppercase(), label.get(1..).unwrap_or(""));
            facts.push(fact(&label, value.clone()));
        }
        // The issues it's about first, then those it mentions; each opens in
        // a drawer when the store has it.
        let mut references = doc.references.clone();
        references.sort_by_key(|r| !r.2);
        let issues = (!references.is_empty()).then(|| {
            div().flex().flex_col().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child("Issues")).children(references.into_iter().enumerate().map(|(i, (repo, number, about))| {
                let repo = repo.unwrap_or_default();
                let found = self.issues.read(cx).issue_by_number(&repo, number);
                let title = found.as_ref().map(|f| f.title.clone()).unwrap_or_default();
                let url = format!("https://github.com/{repo}/issues/{number}");
                let repo_for_link = repo.clone();
                div()
                    .id(SharedString::from(format!("doc-issue-{seq}-{i}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_0p5()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.tile))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| match &found {
                        Some(issue) => this.push_drawer(issue.clone(), cx),
                        // Not synced: looked up on GitHub, then its drawer.
                        None => this.open_item(ItemLink { id: None, repo: repo_for_link.clone(), number, title: String::new(), url: url.clone(), pull: None, open: None }, cx),
                    }))
                    .child(div().text_color(theme.selected).child(format!("{}#{number}", repo.rsplit('/').next().unwrap_or(&repo))))
                    .child(div().flex_1().truncate().child(title))
                    .child(quiet(if about { "about".into() } else { "mentions".into() }))
            }))
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_5()
                    .py_4()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(doc.title.clone()))
                    .child(quiet(format!("{} · {}", doc.harness, doc.path)))
                    .when_some(doc.summary.clone(), |d, s| d.child(div().text_color(theme.secondary).child(s)))
                    .child(div().flex().flex_row().flex_wrap().gap_x_6().gap_y_3().children(facts)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .p_5()
                    .children(crate::harness::open_tasks(&format!("drawer-{seq}"), doc, theme, cx).map(|tasks| {
                        div().flex().flex_col().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Open Tasks · {}", doc.tasks - doc.tasks_done))).child(tasks)
                    }))
                    .children(issues)
                    .child(markdown(&format!("doc-{seq}"), doc.body(), theme)),
            )
    }

    // MARK: Switcher

    /// Behind an open switcher: a click anywhere else closes it.
    fn switcher_backdrop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("switcher-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.remotes.is_some() {
                        this.close_remotes(window, cx);
                    } else {
                        this.close_switcher(window, cx);
                    }
                }),
            )
    }

    fn switcher_panel(&self, switcher: &Switcher, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let pick = switcher.pick;
        let matches = self.switcher_items(pick, &switcher.query);
        let current = match pick {
            Pick::Folder => self.folder.as_ref().map(|f| f.location.key()),
            Pick::Project => self.project.clone(),
        };
        let typing_path = switcher.server.as_ref().map(|s| s.name());
        let (prompt, none) = match (pick, &typing_path) {
            (_, Some(server)) => (format!("A folder's path on {server}, such as ~/Code/acme"), String::new()),
            (Pick::Folder, None) => ("Find a harness".to_string(), "No harness matches".to_string()),
            (Pick::Project, None) => ("Find a project".to_string(), "No project matches".to_string()),
        };
        let matches = if typing_path.is_some() { Vec::new() } else { matches };
        let recents = if pick == Pick::Folder { crate::folders::recent() } else { Vec::new() };
        // Typing a path on a server: what Return does, in place of the list.
        let typing_note = typing_path.as_ref().map(|server| {
            div()
                .mx_1()
                .px_2()
                .py_1p5()
                .text_sm()
                .text_color(theme.secondary)
                .child(format!("Return opens it on {server}; Escape goes back. It's read there, and its sessions run there."))
        });
        // Open Recent's footer, as Zed's: open a folder here or on a server.
        let footer_button = |id: &'static str, label: &'static str, keys: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(theme.row_selected))
                .child(label)
                .when(!keys.is_empty(), |d| d.child(div().text_xs().text_color(theme.tertiary).child(keys)))
        };
        // The project picker's: its projects are managed in Settings.
        let project_footer = (pick == Pick::Project).then(|| {
            div()
                .px_2()
                .py_1()
                .flex()
                .flex_row()
                .justify_end()
                .gap_1()
                .border_t_1()
                .border_color(theme.border)
                .child(footer_button("switcher-add-project", "Add Project", "").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.switcher = None;
                    this.navigate(Nav::Settings, false, window, cx);
                    if let Page::Settings(page) = this.current_page() {
                        page.update(cx, |page, cx| page.start_adding_project(window, cx));
                    }
                })))
                .child(footer_button("switcher-manage-projects", "Manage Projects", "⌘,").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.switcher = None;
                    this.navigate(Nav::Settings, false, window, cx);
                })))
        });
        let footer = (pick == Pick::Folder && typing_path.is_none()).then(|| {
            div()
                .px_2()
                .py_1()
                .flex()
                .flex_row()
                .justify_end()
                .gap_1()
                .border_t_1()
                .border_color(theme.border)
                .child(footer_button("switcher-open-folder", "Open Local Folder", "⌘O").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.pick_folder(window, cx))))
                .child(footer_button("switcher-open-remote", "Open Remote Folder", "").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.switcher = None;
                    this.toggle_remotes(window, cx);
                })))
        });
        div()
            .id("switcher")
            .track_focus(&self.switcher_focus)
            .on_key_down(cx.listener(Self::switcher_key))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .occlude()
            .mt_1()
            .w(px(420.))
            .max_h(px(520.))
            .flex()
            .flex_col()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded_lg()
            .shadow_lg()
            .overflow_hidden()
            // The search, caret first, as Zed's.
            .child(
                div()
                    .px_3()
                    .py_2p5()
                    .text_base()
                    .border_b_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_row()
                    .child(div().text_color(theme.selected).child(if switcher.query.is_empty() { "|" } else { "" }))
                    .map(|d| {
                        if switcher.query.is_empty() {
                            d.child(div().text_color(theme.tertiary).child(prompt))
                        } else {
                            d.child(switcher.query.clone()).child(div().text_color(theme.selected).child("|"))
                        }
                    }),
            )
            .children(typing_note)
            .child(
                div()
                    .id("switcher-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_1()
                    .children(matches.iter().enumerate().map(|(index, (label, key))| {
                        let highlighted = index == switcher.highlighted;
                        let is_current = current.as_ref() == Some(key);
                        let chosen = key.clone();
                        let row = div()
                            .id(("switcher-item", index))
                            .mx_1()
                            .px_2()
                            .rounded_md()
                            .flex()
                            .flex_row()
                            .cursor_pointer()
                            .when(highlighted, |d| d.bg(theme.row_selected))
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.choose(pick, chosen.clone(), window, cx)));
                        match pick {
                            // One line, as Zed's Open Recent: this Mac or a
                            // server by its icon, the name, then where it is,
                            // muted; the window's own folder ticked at the end.
                            Pick::Folder => {
                                let recent = recents.iter().find(|r| &r.location.key() == key);
                                let remote = recent.is_some_and(|r| r.location.server.is_some());
                                let place = recent.map_or_else(String::new, |r| {
                                    let path = home_relative(&r.location.path);
                                    match &r.location.server {
                                        Some(server) => format!("{} · {path}", server.name()),
                                        None => path,
                                    }
                                });
                                row.py_1()
                                    .items_center()
                                    .gap_2()
                                    .child(gpui::svg().path(if remote { "icons/server.svg" } else { "icons/screen.svg" }).size(px(14.)).flex_none().text_color(theme.secondary))
                                    .child(div().flex_none().max_w(px(160.)).truncate().child(label.clone()))
                                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(theme.tertiary).child(place))
                                    .child(div().flex_none().w(px(14.)).text_color(theme.selected).child(if is_current { "✓" } else { "" }))
                            }
                            Pick::Project => {
                                let detail = self.projects.iter().find(|p| &p.id == key).map_or_else(String::new, |p| {
                                    let repos = match p.repos.len() {
                                        0 => "every repo".to_string(),
                                        1 => "1 repo".to_string(),
                                        n => format!("{n} repos"),
                                    };
                                    format!("{repos} • {}", p.id)
                                });
                                row.py_1p5()
                                    .items_start()
                                    .gap_3()
                                    .child(div().w(px(16.)).pt_0p5().text_color(theme.selected).child(if is_current { "✓" } else { "" }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().text_base().truncate().child(label.clone()))
                                            .child(div().text_sm().text_color(theme.secondary).truncate().child(detail)),
                                    )
                            }
                        }
                    }))
                    .when(matches.is_empty() && typing_path.is_none(), |d| d.child(div().px_3().py_2().text_color(theme.secondary).child(none))),
            )
            .children(footer)
            .children(project_footer)
    }
}

/// A path with the home folder as ~, as Zed shows one. A server's path is
/// already as it was typed there.
fn home_relative(path: &std::path::Path) -> String {
    let shown = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && shown.starts_with(&home) => format!("~{}", &shown[home.len()..]),
        _ => shown,
    }
}

/// `SessionBrief.make` for an issue: its facts, description, recent
/// comments, and how work goes in the harness.
fn work_brief(issue: &IssueItem, text: Option<&IssueText>, parent: Option<&IssueItem>, launch: &crate::launch::Launch) -> String {
    let reference = format!("{}#{}", issue.repo, issue.number);
    let mut out = format!("# {reference}: {}\n\n{}\n\n", issue.title, issue.url);
    let mut facts = vec![format!(
        "- State: {}",
        match (issue.is_open(), issue.not_planned) {
            (true, _) => "open",
            (false, true) => "closed, not planned",
            (false, false) => "closed",
        }
    )];
    if let Some(kind) = &issue.issue_type {
        facts.push(format!("- Type: {kind}"));
    }
    if !issue.labels.is_empty() {
        facts.push(format!("- Labels: {}", issue.labels.join(", ")));
    }
    if let Some(milestone) = &issue.milestone {
        facts.push(format!("- Milestone: {milestone}"));
    }
    if let Some(author) = &issue.author_login {
        facts.push(format!("- Opened by: @{author}, {}", issue.created_at.with_timezone(&Local).format("%-d %b %Y")));
    }
    if !issue.assignee_logins.is_empty() {
        facts.push(format!("- Assignees: {}", issue.assignee_logins.iter().map(|l| format!("@{l}")).collect::<Vec<_>>().join(", ")));
    }
    if let Some(parent) = parent {
        facts.push(format!("- Parent: #{} {} ({})", parent.number, parent.title, parent.url));
    }
    for (board, values) in &issue.boards {
        let fields: Vec<String> = values.iter().map(|(name, value)| format!("{name} {value}")).collect();
        facts.push(format!("- Board \"{board}\": {}", fields.join(", ")));
    }
    for pr in &issue.linked_prs {
        let state = if pr.merged_at.is_some() { "merged".to_string() } else { pr.state.to_lowercase() };
        facts.push(format!("- Linked PR: #{}, {state} ({})", pr.number, pr.url));
    }
    out.push_str(&facts.join("\n"));
    out.push_str("\n\n## Description\n\n");
    match text.map(|t| t.body.trim()).filter(|b| !b.is_empty()) {
        Some(body) => out.push_str(body),
        None => out.push_str("(No description.)"),
    }
    out.push_str("\n\n");
    if let Some(text) = text.filter(|t| !t.comments.is_empty()) {
        let total = text.comment_count.unwrap_or(text.comments.len());
        if total > text.comments.len() {
            out.push_str(&format!("## Recent comments ({} of {total})\n\n", text.comments.len()));
        } else {
            out.push_str("## Comments\n\n");
        }
        for comment in &text.comments {
            let at = comment.at.map(|at| format!(", {}", at.with_timezone(&Local).format("%-d %b %Y %H:%M"))).unwrap_or_default();
            out.push_str(&format!("### @{}{at}\n\n{}\n\n", comment.author, comment.body.trim()));
        }
    }
    out.push_str(&crate::launch::working_here(&launch.harness_repo, &launch.harness_path, &launch.branch, Some(&reference), &issue.repo, false));
    out
}

/// The tab column's foot and the Message composer beside it: one height,
/// so they line up as a strip.
const FOOT_HEIGHT: f32 = 40.;

/// What a tab's icon tells: claude working, claude asking you something,
/// finished and not looked at since, or nothing to say.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabSignal {
    Working,
    Asking,
    Done,
    Quiet,
    Ended,
}

/// A page's icon, on its tab and its row in the navigation.
fn nav_icon(nav: Nav) -> &'static str {
    match nav {
        Nav::PullRequests | Nav::Pull(_) => "icons/pull_request.svg",
        Nav::Issues => crate::icons::ISSUE,
        Nav::Scorecards => "icons/table.svg",
        Nav::Ci => "icons/play_outlined.svg",
        Nav::Activity => "icons/git_graph.svg",
        Nav::Harness(kind) => kind.icon(),
        Nav::HarnessFiles => "icons/folder.svg",
        Nav::ReviewPreview => "icons/eye.svg",
        Nav::SchedulePreview => "icons/clock.svg",
        Nav::WorkflowsPreview => "icons/git_graph.svg",
        Nav::Blueprints => "icons/git_graph.svg",
        Nav::Planning => "icons/list_todo.svg",
        Nav::Settings => "icons/settings.svg",
        Nav::AgentMetrics => "icons/sparkle.svg",
        Nav::Releases => "icons/box.svg",
        Nav::Scans => crate::icons::SHIELD,
        Nav::Sbom => "icons/box.svg",
        Nav::Session(_) => "icons/sparkle.svg",
        _ => "icons/file.svg",
    }
}



impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let display = || window.display(cx).and_then(|d| d.uuid().ok()).map(|u| u.to_string());
        self.window_place = match window.window_bounds() {
            gpui::WindowBounds::Windowed(b) => Some(crate::state::SavedBounds { x: b.origin.x.into(), y: b.origin.y.into(), width: b.size.width.into(), height: b.size.height.into(), maximized: false, display: display() }),
            gpui::WindowBounds::Maximized(b) => Some(crate::state::SavedBounds { x: b.origin.x.into(), y: b.origin.y.into(), width: b.size.width.into(), height: b.size.height.into(), maximized: true, display: display() }),
            // Full screen comes back as the window it was.
            gpui::WindowBounds::Fullscreen(_) => self.window_place.clone(),
        };
        self.persist(cx);
        // A closed tab takes its focus with it, and with nothing focused the
        // window's shortcuts (another ⌘W) go nowhere: the tab now showing
        // takes it.
        if window.focused(cx).is_none() && self.switcher.is_none() {
            self.focus_current(window, cx);
        }
        // The session on screen is seen as it is now.
        if window.is_window_active() {
            if let Some(Nav::Session(id)) = self.current() {
                self.seen.insert(id, chrono::Local::now());
            }
        }
        // A promised file or picture dropped on the window goes to New
        // Issue while it shows.
        crate::promise_drop::set_accepting(self.new_issue_showing().is_some());
        // Only the session in view reads its folder's changes.
        let current = self.current();
        for page in &self.sessions {
            let visible = current == Some(Nav::Session(page.read(cx).id));
            page.update(cx, |page, cx| page.set_visible(visible, cx));
        }
        let theme = Theme::new(matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark));
        let center = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(!self.tabs_on_left, |d| d.child(self.tab_bar(&theme, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(self.page(&theme, cx))
                    .when(!self.drawers.is_empty(), |d| d.child(self.drawer_stack(&theme, cx)))
                    // New Issue covers the page and its drawers, which stay
                    // as they were for Back.
                    .when_some(self.new_issue_showing(), |d, form| d.child(div().absolute().top_0().left_0().right_0().bottom_0().occlude().child(form))),
            )
            // Message's composer along the bottom, where messages are typed.
            .when_some(self.broadcast_bar(&theme, cx), |d, bar| d.child(bar))
;
        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleHarness, _, cx| {
                this.toggle_harness(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewAgentSession, window, cx| {
                if this.agent_picker.is_some() {
                    this.close_agent_picker(window, cx);
                } else {
                    this.open_agent_picker(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewClaudeSession, window, cx| this.new_session(Kind::Claude, window, cx)))
            .on_action(cx.listener(|this, _: &NewAgySession, window, cx| this.new_session(Kind::Agy, window, cx)))
            .on_action(cx.listener(|_this, _: &UseClaudeDefault, _, cx| {
                crate::agent::set_default_provider(crate::agent::Provider::Claude);
                cx.notify();
            }))
            .on_action(cx.listener(|_this, _: &UseAgyDefault, _, cx| {
                crate::agent::set_default_provider(crate::agent::Provider::Agy);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewTerminal, window, cx| this.new_session(Kind::Shell, window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh_quietly(cx)))
            .on_action(cx.listener(|this, _: &ToggleTabsOnLeft, _, cx| {
                this.tabs_on_left = !this.tabs_on_left;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSync, _, cx| {
                this.sync.open = !this.sync.open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NewAsk, window, cx| this.open_form(crate::launch::Flow::Ask, None, window, cx)))
            .on_action(cx.listener(|this, _: &NewQuickChange, window, cx| this.open_form(crate::launch::Flow::QuickChange, None, window, cx)))
            .on_action(cx.listener(|this, _: &NewPlan, window, cx| this.open_form(crate::launch::Flow::Plan, None, window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.close_tab(this.active, window, cx)))
            .on_action(cx.listener(|this, _: &NewWindow, _, cx| this.new_window(cx)))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSwitcher, window, cx| this.open_switcher(Pick::Folder, window, cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.pick_folder(window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.navigate(Nav::Settings, false, window, cx)))
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| this.check_for_updates(window, cx)))
            // Global Voice Command Bar shortcut (works anywhere in the window).
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if crate::dictate::is_command_key_down(event) {
                    cx.stop_propagation();
                    // On macOS, Command-key repeats come via performKeyEquivalent with
                    // is_held == false; ignore repeats while a hold-to-talk press is active.
                    if !event.is_held && !this.voice_hud.as_ref().is_some_and(|h| h.dictation.is_holding()) {
                        let hold = crate::dictate::prefs().hold_to_talk;
                        this.toggle_voice_hud(hold, window, cx);
                    }
                    return;
                }
                if this.voice_hud.is_some() {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_voice_hud(window, cx);
                        return;
                    }
                    if let Some(hud) = &this.voice_hud {
                        match &hud.stage {
                            VoiceHudStage::Confirm { command, .. } if matches!(event.keystroke.key.as_str(), "enter" | "return") => {
                                let cmd = command.clone();
                                cx.stop_propagation();
                                this.execute_voice_command(cmd, window, cx);
                                return;
                            }
                            VoiceHudStage::Pick { choices, .. } => {
                                if let Ok(n) = event.keystroke.key.parse::<usize>() {
                                    if n >= 1 && n <= choices.len() {
                                        let cmd = choices[n - 1].2.clone();
                                        cx.stop_propagation();
                                        this.confirm_or_execute_voice_command(cmd, window, cx);
                                        return;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    return;
                }
                if !crate::dictate::is_trigger_key_down(event) {
                    return;
                }
                if this.marra_dock.as_ref().is_some_and(|m| m.focus_handle(cx).contains_focused(window, cx)) {
                    return;
                }
                if let Some(Nav::Session(id)) = this.tabs.get(this.active).map(|t| t.nav) {
                    if let Some(session) = this.session(id, cx) {
                        cx.stop_propagation();
                        if !event.is_held {
                            session.update(cx, |s, cx| s.press_dictation_key(window, cx));
                        }
                    }
                }
            }))
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
                if this.voice_hud.as_ref().is_some_and(|h| h.dictation.is_holding()) && crate::dictate::is_command_key_up(event) {
                    cx.stop_propagation();
                    this.release_voice_hud_hold(cx);
                    return;
                }
                if !crate::dictate::is_trigger_key_up(event) {
                    return;
                }
                if this.marra_dock.as_ref().is_some_and(|m| m.focus_handle(cx).contains_focused(window, cx)) {
                    return;
                }
                if let Some(Nav::Session(id)) = this.tabs.get(this.active).map(|t| t.nav) {
                    if let Some(session) = this.session(id, cx) {
                        session.update(cx, |s, cx| s.release_dictation_hold(cx));
                    }
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, window, cx| {
                if this.voice_hud.as_ref().is_some_and(|h| h.dictation.is_holding()) && crate::dictate::is_command_modifier_released(&event.modifiers) {
                    this.release_voice_hud_hold(cx);
                    return;
                }
                if !crate::dictate::is_trigger_modifier_released(&event.modifiers) {
                    return;
                }
                if this.marra_dock.as_ref().is_some_and(|m| m.focus_handle(cx).contains_focused(window, cx)) {
                    return;
                }
                if let Some(Nav::Session(id)) = this.tabs.get(this.active).map(|t| t.nav) {
                    if let Some(session) = this.session(id, cx) {
                        session.update(cx, |s, cx| s.release_dictation_hold(cx));
                    }
                }
            }))
            // Escape closes the top drawer; the switcher takes it first when open.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.voice_mode.is_some() {
                    this.stop_voice_mode(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && this.sign_in.is_some() {
                    this.cancel_sign_in(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && this.agent_picker.is_some() {
                    this.close_agent_picker(window, cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && (this.account_open || this.new_menu_open) {
                    this.account_open = false;
                    this.new_menu_open = false;
                    cx.notify();
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && this.switcher.is_none() && !this.drawers.is_empty() {
                    this.pop_drawer(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.fg)
            .font_family(".SystemUIFont")
            .text_sm()
            .child(self.title_bar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(self.sidebar_open, |d| d.child(self.sidebar(&theme, cx)))
                    .when(self.harness_open, |d| d.child(self.harness_panel(&theme, cx)))
                    .when(self.tabs_on_left, |d| d.child(self.tab_column(&theme, cx)))
                    .child(center)
                    .when(self.inspector_open && self.inspector.is_some(), |d| d.child(self.inspector(&theme, cx)))
                    .when(self.sync.open, |d| d.child(self.sync_panel(&theme, cx)))
                    .when_some(self.marra_dock.clone(), |d, marra| d.child(div().flex_none().w(px(400.)).h_full().border_l_1().border_color(theme.border).child(marra))),
            )
            .child(self.status_bar(&theme, cx))
            .when(self.switcher.is_some() || self.remotes.is_some(), |d| d.child(self.switcher_backdrop(cx)))
            .when(self.account_open, |d| {
                d.child(
                    div()
                        .id("account-backdrop")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                this.account_open = false;
                                cx.notify();
                            }),
                        ),
                )
            })
            .when_some(self.sign_in.as_ref(), |d, step| d.child(self.sign_in_sheet(step, &theme, cx)))
            .when_some(self.schedule_sheet.as_ref().map(|(sheet, _)| sheet.clone()), |d, sheet| {
                d.child(div().id("schedule-sheet-scrim").absolute().top_0().left_0().right_0().bottom_0().occlude().bg(gpui::black().opacity(0.35)).flex().justify_center().pt(px(50.)).child(sheet))
            })
            .when_some(self.review_stack_sheet.as_ref().map(|(sheet, _)| sheet.clone()), |d, sheet| {
                d.child(div().id("review-stack-scrim").absolute().top_0().left_0().right_0().bottom_0().occlude().bg(gpui::black().opacity(0.35)).flex().justify_center().pt(px(50.)).child(sheet))
            })
            .when_some(self.explain.as_ref().map(|(sheet, _)| sheet.clone()), |d, sheet| {
                d.child(
                    div()
                        .id("explain-scrim")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .occlude()
                        .bg(gpui::black().opacity(0.35))
                        .flex()
                        .justify_center()
                        .pt(px(60.))
                        .child(sheet),
                )
            })
            .when_some(self.pr_picker.as_ref().map(|(picker, _)| picker.clone()), |d, picker| {
                d.child(
                    div()
                        .id("picker-scrim")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .occlude()
                        .bg(gpui::black().opacity(0.35))
                        .flex()
                        .justify_center()
                        .pt(px(70.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                this.pr_picker = None;
                                this.focus_current(window, cx);
                                cx.notify();
                            }),
                        )
                        .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(picker)),
                )
            })
            .when_some(self.launch_form.as_ref().map(|(form, _)| form.clone()), |d, form| {
                d.child(
                    div()
                        .id("form-scrim")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .occlude()
                        .bg(gpui::black().opacity(0.35))
                        .flex()
                        .justify_center()
                        .pt(px(90.))
                        .child(form),
                )
            })
            .when_some(self.agent_picker, |d, selected| {
                d.child(
                    div()
                        .id("agent-picker-scrim")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .occlude()
                        .bg(gpui::black().opacity(0.35))
                        .flex()
                        .justify_center()
                        .pt(px(110.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                this.close_agent_picker(window, cx);
                            }),
                        )
                        .child(self.agent_picker_sheet(selected, &theme, cx)),
                )
            })
            .when(self.voice_hud.is_some(), |d| d.child(self.voice_hud_overlay(&theme, cx)))
            .when(self.voice_mode.is_some(), |d| d.child(self.voice_mode_pill(&theme, cx)))
            .when_some(self.voice_toast.clone(), |d, (msg, is_err, _)| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(38.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1p5()
                                .rounded_lg()
                                .border_1()
                                .border_color(if is_err { theme.orange() } else { theme.selected })
                                .bg(theme.popover)
                                .shadow_md()
                                .text_xs()
                                .text_color(if is_err { theme.orange() } else { theme.fg })
                                .child(msg),
                        ),
                )
            })
    }
}

enum VoiceHudStage {
    Input,
    Routing(String),
    Confirm {
        command: crate::voice_cmd::AppCommand,
        title: String,
        detail: String,
    },
    Pick {
        title: String,
        choices: Vec<(String, String, crate::voice_cmd::AppCommand)>,
    },
}

struct VoiceHud {
    focus: FocusHandle,
    input: Entity<editor::Editor>,
    dictation: crate::dictate::Dictation,
    stage: VoiceHudStage,
    error: Option<String>,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceModePhase {
    Listening,
    Thinking,
    Speaking,
}

struct VoiceMode {
    owner: u64,
    phase: VoiceModePhase,
    live_text: String,
    last_reply: String,
    level: f32,
    error: Option<String>,
    history: Vec<crate::voice_convo::Turn>,
    pending_end: bool,
    speaking_started: Option<std::time::Instant>,
    generation: u64,
    _loop: gpui::Task<()>,
}

impl Drop for VoiceMode {
    fn drop(&mut self) {
        crate::dictate::cancel(self.owner);
        crate::dictate::stop_speaking();
    }
}

impl Workspace {
    fn toggle_voice_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_mode.is_some() {
            self.stop_voice_mode(cx);
            return;
        }
        self.start_voice_mode_with(None, window, cx);
    }

    fn start_voice_mode_with(&mut self, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut hud) = self.voice_hud.take() {
            hud.dictation.cancel();
        }
        crate::dictate::stop_speaking();
        let engine = crate::dictate::prefs().voice_engine;
        crate::voice_convo::prewarm(engine);
        let owner = crate::dictate::new_owner();
        let initial_text = initial.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if initial_text.is_none() {
            crate::dictate::start(owner);
        }
        let handle = window.window_handle();
        let loop_task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
            let action = cx
                .update_window(handle, |_, window, cx| {
                    this.update(cx, |ws, cx| {
                        let Some(mode) = ws.voice_mode.as_mut() else {
                            return false;
                        };
                        match mode.phase {
                            VoiceModePhase::Listening => {
                                let snap = crate::dictate::snapshot(mode.owner);
                                mode.level = snap.level;
                                if let Some(err) = snap.error {
                                    mode.error = Some(err);
                                    cx.notify();
                                    return true;
                                }
                                if !snap.transcript.is_empty() {
                                    mode.live_text = snap.transcript.clone();
                                }
                                let silence_limit = crate::dictate::prefs().silence_ms.max(500);
                                let pause_ready = !mode.live_text.trim().is_empty()
                                    && snap.silent_ms.is_some_and(|ms| ms >= silence_limit);
                                let ended_with_text = !snap.active && !mode.live_text.trim().is_empty();
                                if pause_ready || ended_with_text {
                                    let spoken = mode.live_text.trim().to_string();
                                    crate::dictate::cancel(mode.owner);
                                    ws.submit_voice_mode_turn(spoken, window, cx);
                                } else if !snap.active && snap.status == crate::dictate::Status::Idle && mode.live_text.trim().is_empty() {
                                    // macOS SFSpeechRecognizer times out with benign code 1110 if
                                    // the user pauses before speaking; seamlessly re-arm the mic.
                                    crate::dictate::start(mode.owner);
                                    cx.notify();
                                } else {
                                    cx.notify();
                                }
                            }
                            VoiceModePhase::Thinking => {}
                            VoiceModePhase::Speaking => {
                                let timed_out = mode
                                    .speaking_started
                                    .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(45));
                                if timed_out {
                                    crate::dictate::stop_speaking();
                                }
                                if !crate::dictate::is_speaking() || timed_out {
                                    mode.speaking_started = None;
                                    if mode.pending_end {
                                        ws.voice_mode = None;
                                        cx.notify();
                                        return false;
                                    }
                                    // Re-open the mic automatically for the next turn.
                                    mode.phase = VoiceModePhase::Listening;
                                    mode.live_text.clear();
                                    mode.error = None;
                                    crate::dictate::start(mode.owner);
                                    cx.notify();
                                }
                            }
                        }
                        true
                    })
                    .unwrap_or(false)
                })
                .unwrap_or(false);
            if !action {
                break;
            }
        });
        self.voice_mode = Some(VoiceMode {
            owner,
            phase: VoiceModePhase::Listening,
            live_text: initial_text.clone().unwrap_or_default(),
            last_reply: String::new(),
            level: 0.0,
            error: None,
            history: Vec::new(),
            pending_end: false,
            speaking_started: None,
            generation: 0,
            _loop: loop_task,
        });
        if let Some(spoken) = initial_text {
            self.submit_voice_mode_turn(spoken, window, cx);
        }
        cx.notify();
    }

    fn stop_voice_mode(&mut self, cx: &mut Context<Self>) {
        self.voice_mode = None;
        crate::dictate::stop_speaking();
        cx.notify();
    }

    fn interrupt_voice_mode(&mut self, cx: &mut Context<Self>) {
        crate::dictate::stop_speaking();
        if let Some(mode) = self.voice_mode.as_mut() {
            mode.phase = VoiceModePhase::Listening;
            mode.live_text.clear();
            mode.error = None;
            mode.pending_end = false;
            crate::dictate::start(mode.owner);
            cx.notify();
        }
    }

    fn voice_convo_context(&self, cx: &App) -> crate::voice_convo::ConvoContext {
        let nav = self.voice_context(cx);
        let mut waiting = Vec::new();
        for pr in self.work.reviews.iter().take(6) {
            waiting.push(format!("Review requested: {}#{} \"{}\" by {}", pr.repo, pr.number, pr.title, pr.author.as_deref().unwrap_or("someone")));
        }
        for pr in self.work.mine.iter().take(6) {
            if let Some(needs) = pr.needs() {
                if !needs.is_empty() {
                    waiting.push(format!("My PR {}#{} \"{}\": {}", pr.repo, pr.number, pr.title, needs));
                }
            }
        }
        let sessions: Vec<String> = self
            .sessions
            .iter()
            .take(12)
            .map(|s| {
                let s = s.read(cx);
                format!("{} ({})", s.title(cx), s.state.label())
            })
            .collect();
        let blueprints: Vec<String> = crate::blueprint_run::list_runs()
            .into_iter()
            .take(6)
            .map(|r| format!("{} [{} · {}]", r.blueprint.name, r.status.label(), r.current_stage))
            .collect();
        crate::voice_convo::ConvoContext { nav, waiting, sessions, blueprints }
    }

    fn submit_voice_mode_turn(&mut self, utterance: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.voice_mode.as_mut() else { return };
        mode.phase = VoiceModePhase::Thinking;
        mode.level = 0.0;
        mode.error = None;
        mode.generation += 1;
        let gen = mode.generation;
        let history = mode.history.clone();
        let engine = crate::dictate::prefs().voice_engine;
        let ctx = self.voice_convo_context(cx);
        let handle = window.window_handle();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::voice_convo::respond(engine, &utterance, &ctx, &history).map(|r| (utterance, r)) })
                .await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |ws, cx| {
                    let still_here = ws.voice_mode.as_ref().is_some_and(|m| m.generation == gen);
                    if !still_here {
                        return;
                    }
                    match result {
                        Ok((spoken, reply)) => {
                            if let Some(mode) = ws.voice_mode.as_mut() {
                                mode.history.push(crate::voice_convo::Turn { user: spoken, assistant: reply.say.clone() });
                                if mode.history.len() > 10 {
                                    mode.history.remove(0);
                                }
                                mode.last_reply = reply.say.clone();
                                mode.phase = VoiceModePhase::Speaking;
                                mode.speaking_started = Some(std::time::Instant::now());
                                mode.pending_end = reply.end_conversation;
                            }
                            if let Some(cmd) = reply.command {
                                ws.execute_voice_command(cmd, window, cx);
                            }
                            let sentences = crate::voice_convo::split_sentences(&reply.say);
                            if sentences.is_empty() {
                                if let Some(mode) = ws.voice_mode.as_mut() {
                                    if mode.pending_end {
                                        ws.voice_mode = None;
                                    } else {
                                        mode.phase = VoiceModePhase::Listening;
                                        mode.live_text.clear();
                                        crate::dictate::start(mode.owner);
                                    }
                                }
                            } else {
                                for s in sentences {
                                    crate::dictate::speak(&s);
                                }
                            }
                            cx.notify();
                        }
                        Err(err) => {
                            if let Some(mode) = ws.voice_mode.as_mut() {
                                mode.error = Some(err);
                                mode.phase = VoiceModePhase::Listening;
                                mode.live_text.clear();
                                crate::dictate::start(mode.owner);
                            }
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn voice_mode_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mode) = &self.voice_mode else {
            return div().into_any_element();
        };
        let (status_label, tint) = match mode.phase {
            VoiceModePhase::Listening => ("Listening", theme.critical()),
            VoiceModePhase::Thinking => ("Thinking…", theme.selected),
            VoiceModePhase::Speaking => ("Speaking", theme.good()),
        };
        let dot_size = if mode.phase == VoiceModePhase::Listening {
            px(8. + mode.level.clamp(0.0, 1.0) * 5.)
        } else {
            px(9.)
        };
        let engine = crate::dictate::prefs().voice_engine;
        let subtitle = match mode.phase {
            VoiceModePhase::Listening if !mode.live_text.trim().is_empty() => mode.live_text.clone(),
            VoiceModePhase::Listening => "Speak naturally — pause to send, or say \"that's all\" to end.".into(),
            VoiceModePhase::Thinking => format!("\"{}\"", mode.live_text),
            VoiceModePhase::Speaking => mode.last_reply.clone(),
        };
        let has_live_text = mode.phase == VoiceModePhase::Listening && !mode.live_text.trim().is_empty();
        let speaking = mode.phase == VoiceModePhase::Speaking;
        let last_reply = (!mode.last_reply.trim().is_empty() && mode.phase != VoiceModePhase::Speaking)
            .then(|| mode.last_reply.clone());
        let can_replay = !mode.last_reply.trim().is_empty() && !speaking;
        div()
            .absolute()
            .top(px(46.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(560.))
                    .max_w(px(620.))
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(tint)
                    .bg(theme.popover)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().size(dot_size).rounded_full().bg(tint))
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(tint).child(status_label))
                            .child(
                                div()
                                    .id("voice-mode-engine-cycle")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme.tile)
                                    .text_xs()
                                    .text_color(theme.secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                                    .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Click to switch Voice Mode speed tier (Direct API / Fast CLI / Marra)".into())).into())
                                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                        let mut p = crate::dictate::prefs();
                                        p.voice_engine = match p.voice_engine {
                                            crate::dictate::VoiceEngine::LocalModel => crate::dictate::VoiceEngine::DirectApi,
                                            crate::dictate::VoiceEngine::DirectApi => crate::dictate::VoiceEngine::FastCli,
                                            crate::dictate::VoiceEngine::FastCli => crate::dictate::VoiceEngine::Marra,
                                            crate::dictate::VoiceEngine::Marra => crate::dictate::VoiceEngine::LocalModel,
                                        };
                                        crate::dictate::save_prefs(&p);
                                        crate::voice_convo::prewarm(p.voice_engine);
                                        cx.notify();
                                    }))
                                    .child(engine.label()),
                            )
                            .child(div().flex_1())
                            .when(has_live_text, |d| {
                                d.child(
                                    div()
                                        .id("voice-mode-send-now")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(theme.selected)
                                        .text_xs()
                                        .text_color(theme.on_selected)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                            if let Some(mode) = this.voice_mode.as_mut() {
                                                let spoken = mode.live_text.trim().to_string();
                                                if !spoken.is_empty() {
                                                    crate::dictate::cancel(mode.owner);
                                                    this.submit_voice_mode_turn(spoken, window, cx);
                                                }
                                            }
                                        }))
                                        .child("Send"),
                                )
                            })
                            .when(can_replay, |d| {
                                d.child(
                                    div()
                                        .id("voice-mode-replay")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            if let Some(mode) = this.voice_mode.as_mut() {
                                                let reply = mode.last_reply.clone();
                                                if !reply.trim().is_empty() {
                                                    crate::dictate::cancel(mode.owner);
                                                    mode.phase = VoiceModePhase::Speaking;
                                                    mode.speaking_started = Some(std::time::Instant::now());
                                                    for s in crate::voice_convo::split_sentences(&reply) {
                                                        crate::dictate::speak(&s);
                                                    }
                                                    cx.notify();
                                                }
                                            }
                                        }))
                                        .child("Replay"),
                                )
                            })
                            .when(speaking, |d| {
                                d.child(
                                    div()
                                        .id("voice-mode-interrupt")
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.fg)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.row_selected))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.interrupt_voice_mode(cx)))
                                        .child("Interrupt"),
                                )
                            })
                            .child(
                                div()
                                    .id("voice-mode-end")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .text_color(theme.secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_voice_mode(cx)))
                                    .child("End"),
                            ),
                    )
                    .when_some(last_reply, |d, prev| {
                        d.child(div().text_xs().text_color(theme.secondary).child(format!("Gannin: {prev}")))
                    })
                    .child(div().text_sm().text_color(if mode.phase == VoiceModePhase::Listening && mode.live_text.is_empty() { theme.secondary } else { theme.fg }).child(subtitle))
                    .when_some(mode.error.clone(), |d, e| d.child(div().text_xs().text_color(theme.orange()).child(e))),
            )
            .into_any_element()
    }
    fn voice_hud_dictation(&mut self) -> &mut crate::dictate::Dictation {
        &mut self.voice_hud.as_mut().expect("voice_hud active").dictation
    }

    fn toggle_voice_hud(&mut self, hold: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hud) = self.voice_hud.as_mut() {
            if hold {
                // Hold-to-talk: ignore key-repeat presses while already listening;
                // only releasing the key/modifier ends the hold.
                if !hud.dictation.is_active() && matches!(hud.stage, VoiceHudStage::Input) {
                    let input = hud.input.clone();
                    hud.error = None;
                    hud.dictation.start_command(input, true, window, cx, Self::voice_hud_dictation, Self::route_voice_hud);
                    cx.notify();
                }
                return;
            }
            if hud.dictation.is_active() {
                hud.dictation.stop();
                cx.notify();
                return;
            }
            if matches!(hud.stage, VoiceHudStage::Input) {
                let input = hud.input.clone();
                hud.error = None;
                hud.dictation.start_command(input, false, window, cx, Self::voice_hud_dictation, Self::route_voice_hud);
                cx.notify();
                return;
            }
            self.close_voice_hud(window, cx);
            return;
        }
        crate::voice_cmd::prewarm();
        let input = cx.new(|cx| {
            let mut editor = editor::Editor::single_line(window, cx);
            editor.set_placeholder_text("Say what you want naturally — e.g. \"what's Ian waiting on me for?\", \"pick up the seat ledger ticket\", \"review this\"", window, cx);
            editor
        });
        let mut hud = VoiceHud {
            focus: cx.focus_handle(),
            input: input.clone(),
            dictation: crate::dictate::Dictation::new(),
            stage: VoiceHudStage::Input,
            error: None,
            generation: 0,
        };
        hud.dictation.start_command(input, hold, window, cx, Self::voice_hud_dictation, Self::route_voice_hud);
        self.voice_hud = Some(hud);
        cx.notify();
    }

    fn release_voice_hud_hold(&mut self, cx: &mut Context<Self>) {
        if let Some(hud) = self.voice_hud.as_mut() {
            if hud.dictation.release_hold() {
                cx.notify();
            }
        }
    }

    fn close_voice_hud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut hud) = self.voice_hud.take() {
            hud.dictation.cancel();
        }
        self.focus_current(window, cx);
        cx.notify();
    }

    fn show_voice_toast(&mut self, msg: String, is_err: bool, cx: &mut Context<Self>) {
        self.voice_toast_gen += 1;
        let id = self.voice_toast_gen;
        self.voice_toast = Some((msg, is_err, id));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.voice_toast.as_ref().is_some_and(|(_, _, cur)| *cur == id) {
                    this.voice_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Active or first open `PrsPage` tab in this window, if any.
    fn prs_page(&self) -> Option<Entity<PrsPage>> {
        if let Page::Prs(p) = self.current_page() {
            return Some(p);
        }
        self.tabs.iter().find_map(|t| if let Page::Prs(p) = &t.page { Some(p.clone()) } else { None })
    }

    /// Pull requests matching `number` (and optionally `repo`), from an open
    /// `PrsPage` tab or straight from the org's PR cache.
    fn voice_prs_by_number(&self, number: i64, repo: Option<&str>, cx: &App) -> Vec<PrItem> {
        if let Some(page) = self.prs_page() {
            return page.read(cx).prs_by_number(number, repo);
        }
        let Some(org) = self.org.as_deref() else { return Vec::new() };
        let Ok(prs) = crate::prs::load_cached(org) else { return Vec::new() };
        let mut matches: Vec<PrItem> = prs
            .iter()
            .filter(|pr| {
                pr.number == number
                    && repo.is_none_or(|r| pr.repo.eq_ignore_ascii_case(r) || pr.repo_name.eq_ignore_ascii_case(r))
            })
            .cloned()
            .collect();
        matches.sort_by_key(|p| (p.state != PrState::Open, p.repo.clone()));
        matches
    }

    /// Pull requests matching a natural-language topic/title/author query,
    /// from an open `PrsPage` tab or straight from the org's PR cache.
    fn voice_search_prs(&self, query: &str, repo: Option<&str>, cx: &App) -> Vec<PrItem> {
        if let Some(page) = self.prs_page() {
            return page.read(cx).search_prs(query, repo);
        }
        let Some(org) = self.org.as_deref() else { return Vec::new() };
        let Ok(prs) = crate::prs::load_cached(org) else { return Vec::new() };
        crate::prs::search_items(&prs, query, repo)
    }

    fn voice_context(&self, cx: &App) -> crate::voice_cmd::ContextSnapshot {
        let me = self.viewer.as_ref().map(|v| v.login.as_str());
        let mut people_map: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let mut repo_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let (pr_people, open_prs) = match self.prs_page() {
            Some(page) => {
                let p = page.read(cx);
                for r in p.repos() {
                    repo_set.insert(r);
                }
                (p.people(), p.open_pr_summaries(me, 35))
            }
            None => {
                let cached = self
                    .org
                    .as_deref()
                    .and_then(|o| crate::prs::load_cached(o).ok())
                    .unwrap_or_else(|| std::sync::Arc::new(Vec::new()));
                for pr in cached.iter() {
                    repo_set.insert(pr.repo.clone());
                }
                let people: Vec<(String, String)> = cached
                    .iter()
                    .filter_map(|p| p.author.clone().map(|l| (l, p.author_name.clone().unwrap_or_default())))
                    .collect();
                let summaries = crate::prs::voice_summary_lines(&cached, me, 35);
                (people, summaries)
            }
        };
        for (login, name) in pr_people.into_iter().chain(self.issues.read(cx).people()) {
            let entry = people_map.entry(login).or_default();
            if entry.is_empty() && !name.is_empty() {
                *entry = name;
            }
        }
        for r in self.issues.read(cx).repos() {
            repo_set.insert(r);
        }
        for p in &self.projects {
            for r in &p.repos {
                repo_set.insert(r.clone());
            }
        }
        let tabs: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|t| match t.nav {
                Nav::Session(id) => Some(t.name.clone().unwrap_or_else(|| self.session(id, cx).map(|s| s.read(cx).title(cx)).unwrap_or_default())),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect();
        let active_item = if let Some(drawer) = self.drawers.last() {
            match &drawer.item {
                DrawerItem::Pull(pr) => Some(format!(
                    "PR {}#{} \"{}\" by @{}",
                    pr.repo,
                    pr.number,
                    pr.title,
                    pr.author.as_deref().unwrap_or("unknown")
                )),
                DrawerItem::Issue(d) => Some(format!("Issue {}#{} \"{}\"", d.issue.repo, d.issue.number, d.issue.title)),
                DrawerItem::Doc(doc) => Some(format!("Doc \"{}\"", doc.title)),
            }
        } else if let Page::Pull(pull) = self.current_page() {
            let pr = pull.read(cx).pr();
            Some(format!(
                "PR {}#{} \"{}\" by @{}",
                pr.repo,
                pr.number,
                pr.title,
                pr.author.as_deref().unwrap_or("unknown")
            ))
        } else if let Some(Nav::Session(id)) = self.current() {
            self.session(id, cx).map(|s| format!("Session tab \"{}\"", s.read(cx).title(cx)))
        } else {
            None
        };
        let open_issues = self.issues.read(cx).open_issue_summaries(me, 35);
        let current_page = self.current().map(|n| format!("{n:?}")).unwrap_or_else(|| "None".into());
        crate::voice_cmd::ContextSnapshot {
            org: self.org.clone(),
            me: self.viewer.as_ref().map(|v| v.login.clone()),
            current_page,
            active_item,
            repos: repo_set.into_iter().collect(),
            people: people_map.into_iter().collect(),
            tabs,
            open_prs,
            open_issues,
        }
    }

    fn route_voice_hud(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hud) = self.voice_hud.as_mut() else { return };
        hud.dictation.cancel();
        let text = hud.input.read(cx).text(cx).trim().to_string();
        if text.is_empty() {
            return;
        }
        let ctx = self.voice_context(cx);
        // Tier 1: instant local match (~0ms, zero spinner flicker).
        if let Some(cmd) = crate::voice_cmd::parse_fast(&text, &ctx) {
            self.handle_routed_voice_command(cmd, window, cx);
            return;
        }
        // Tier 2: warm headless Haiku / Agy JSON router off the main thread.
        let Some(hud) = self.voice_hud.as_mut() else { return };
        hud.generation += 1;
        let gen = hud.generation;
        hud.error = None;
        hud.stage = VoiceHudStage::Routing(text.clone());
        let hud_focus = hud.focus.clone();
        window.focus(&hud_focus, cx);
        cx.notify();
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { crate::voice_cmd::route(&text, &ctx) })
                .await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let still_same = this.voice_hud.as_ref().is_some_and(|h| h.generation == gen);
                    if !still_same {
                        return;
                    }
                    match outcome {
                        Ok(crate::voice_cmd::RouteResult::Command(cmd)) => {
                            this.handle_routed_voice_command(cmd, window, cx);
                        }
                        Ok(crate::voice_cmd::RouteResult::Unknown(reason)) => {
                            if let Some(hud) = this.voice_hud.as_mut() {
                                hud.stage = VoiceHudStage::Input;
                                hud.error = Some(reason);
                                let input_focus = hud.input.focus_handle(cx);
                                window.focus(&input_focus, cx);
                            }
                            cx.notify();
                        }
                        Err(err) => {
                            if let Some(hud) = this.voice_hud.as_mut() {
                                hud.stage = VoiceHudStage::Input;
                                hud.error = Some(err);
                                let input_focus = hud.input.focus_handle(cx);
                                window.focus(&input_focus, cx);
                            }
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn handle_routed_voice_command(&mut self, cmd: crate::voice_cmd::AppCommand, window: &mut Window, cx: &mut Context<Self>) {
        use crate::voice_cmd::AppCommand;
        // Resolve ambiguous issue/PR numbers across repos before executing/confirming.
        match &cmd {
            AppCommand::OpenIssue { number, repo } | AppCommand::WorkOnIssue { number, repo } => {
                let matches = self.issues.read(cx).issues_by_number(*number, repo.as_deref());
                if matches.is_empty() {
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Input;
                        hud.error = Some(format!("Couldn't find issue #{number} in this org's synced cache."));
                        let input_focus = hud.input.focus_handle(cx);
                        window.focus(&input_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                if matches.len() > 1 {
                    let is_work = matches!(cmd, AppCommand::WorkOnIssue { .. });
                    let choices = matches
                        .into_iter()
                        .take(9)
                        .map(|i| {
                            let next = if is_work {
                                AppCommand::WorkOnIssue { number: i.number, repo: Some(i.repo.clone()) }
                            } else {
                                AppCommand::OpenIssue { number: i.number, repo: Some(i.repo.clone()) }
                            };
                            (format!("{}#{}", i.repo, i.number), i.title, next)
                        })
                        .collect();
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Pick {
                            title: format!("Multiple issues match #{number} — pick one (1–9):"),
                            choices,
                        };
                        let hud_focus = hud.focus.clone();
                        window.focus(&hud_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                let matched = &matches[0];
                let resolved = if matches!(cmd, AppCommand::WorkOnIssue { .. }) {
                    AppCommand::WorkOnIssue { number: matched.number, repo: Some(matched.repo.clone()) }
                } else {
                    AppCommand::OpenIssue { number: matched.number, repo: Some(matched.repo.clone()) }
                };
                self.confirm_or_execute_voice_command(resolved, window, cx);
                return;
            }
            AppCommand::OpenPr { number, repo } | AppCommand::ReviewPr { number, repo } => {
                let matches = self.voice_prs_by_number(*number, repo.as_deref(), cx);
                if matches.is_empty() {
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Input;
                        hud.error = Some(format!("Couldn't find PR #{number} in this org's synced cache."));
                        let input_focus = hud.input.focus_handle(cx);
                        window.focus(&input_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                if matches.len() > 1 {
                    let is_review = matches!(cmd, AppCommand::ReviewPr { .. });
                    let choices = matches
                        .into_iter()
                        .take(9)
                        .map(|p| {
                            let next = if is_review {
                                AppCommand::ReviewPr { number: p.number, repo: Some(p.repo.clone()) }
                            } else {
                                AppCommand::OpenPr { number: p.number, repo: Some(p.repo.clone()) }
                            };
                            (format!("{}#{}", p.repo, p.number), p.title, next)
                        })
                        .collect();
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Pick {
                            title: format!("Multiple pull requests match #{number} — pick one (1–9):"),
                            choices,
                        };
                        let hud_focus = hud.focus.clone();
                        window.focus(&hud_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                let matched = &matches[0];
                let resolved = if matches!(cmd, AppCommand::ReviewPr { .. }) {
                    AppCommand::ReviewPr { number: matched.number, repo: Some(matched.repo.clone()) }
                } else {
                    AppCommand::OpenPr { number: matched.number, repo: Some(matched.repo.clone()) }
                };
                self.confirm_or_execute_voice_command(resolved, window, cx);
                return;
            }
            AppCommand::FindIssue { query, work, repo } => {
                let matches = self.issues.read(cx).search_issues(query, repo.as_deref());
                if matches.is_empty() {
                    let fallback = AppCommand::FilterIssues(crate::date_filter::IssueFilterSpec {
                        state: Some("open".into()),
                        repo: repo.clone(),
                        search: Some(query.clone()),
                        ..Default::default()
                    });
                    self.confirm_or_execute_voice_command(fallback, window, cx);
                    return;
                }
                if matches.len() > 1 {
                    let is_work = *work;
                    let choices = matches
                        .into_iter()
                        .take(9)
                        .map(|i| {
                            let next = if is_work {
                                AppCommand::WorkOnIssue { number: i.number, repo: Some(i.repo.clone()) }
                            } else {
                                AppCommand::OpenIssue { number: i.number, repo: Some(i.repo.clone()) }
                            };
                            (format!("{}#{}", i.repo, i.number), i.title, next)
                        })
                        .collect();
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Pick {
                            title: format!("Issues matching \"{query}\" — pick one (1–9):"),
                            choices,
                        };
                        let hud_focus = hud.focus.clone();
                        window.focus(&hud_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                let matched = &matches[0];
                let resolved = if *work {
                    AppCommand::WorkOnIssue { number: matched.number, repo: Some(matched.repo.clone()) }
                } else {
                    AppCommand::OpenIssue { number: matched.number, repo: Some(matched.repo.clone()) }
                };
                self.confirm_or_execute_voice_command(resolved, window, cx);
                return;
            }
            AppCommand::FindPr { query, review, repo } => {
                let matches = self.voice_search_prs(query, repo.as_deref(), cx);
                if matches.is_empty() {
                    let fallback = AppCommand::FilterPrs(crate::date_filter::PrFilterSpec {
                        state: Some("open".into()),
                        repo: repo.clone(),
                        search: Some(query.clone()),
                        ..Default::default()
                    });
                    self.confirm_or_execute_voice_command(fallback, window, cx);
                    return;
                }
                if matches.len() > 1 {
                    let is_review = *review;
                    let choices = matches
                        .into_iter()
                        .take(9)
                        .map(|p| {
                            let next = if is_review {
                                AppCommand::ReviewPr { number: p.number, repo: Some(p.repo.clone()) }
                            } else {
                                AppCommand::OpenPr { number: p.number, repo: Some(p.repo.clone()) }
                            };
                            (format!("{}#{}", p.repo, p.number), p.title, next)
                        })
                        .collect();
                    if let Some(hud) = self.voice_hud.as_mut() {
                        hud.stage = VoiceHudStage::Pick {
                            title: format!("Pull requests matching \"{query}\" — pick one (1–9):"),
                            choices,
                        };
                        let hud_focus = hud.focus.clone();
                        window.focus(&hud_focus, cx);
                    }
                    cx.notify();
                    return;
                }
                let matched = &matches[0];
                let resolved = if *review {
                    AppCommand::ReviewPr { number: matched.number, repo: Some(matched.repo.clone()) }
                } else {
                    AppCommand::OpenPr { number: matched.number, repo: Some(matched.repo.clone()) }
                };
                self.confirm_or_execute_voice_command(resolved, window, cx);
                return;
            }
            _ => {}
        }
        self.confirm_or_execute_voice_command(cmd, window, cx);
    }

    fn confirm_or_execute_voice_command(&mut self, cmd: crate::voice_cmd::AppCommand, window: &mut Window, cx: &mut Context<Self>) {
        use crate::voice_cmd::AppCommand;
        if cmd.needs_confirm() && !crate::dictate::prefs().command_auto_run {
            let (title, detail) = match &cmd {
                AppCommand::WorkOnIssue { number, repo } => {
                    let item = self.issues.read(cx).issues_by_number(*number, repo.as_deref()).into_iter().next();
                    match item {
                        Some(i) => (format!("Start work on {}#{}", i.repo, i.number), i.title),
                        None => (cmd.summary(), String::new()),
                    }
                }
                AppCommand::ReviewPr { number, repo } => {
                    let item = self.voice_prs_by_number(*number, repo.as_deref(), cx).into_iter().next();
                    match item {
                        Some(p) => (format!("Review {}#{}", p.repo, p.number), p.title),
                        None => (cmd.summary(), String::new()),
                    }
                }
                AppCommand::OpenAsk { title, prompt } => (
                    title
                        .as_deref()
                        .filter(|t| !t.trim().is_empty())
                        .map(|t| format!("Open Ask: {t}"))
                        .unwrap_or_else(|| "Open Ask session".into()),
                    prompt.clone(),
                ),
                _ => (cmd.summary(), String::new()),
            };
            if let Some(hud) = self.voice_hud.as_mut() {
                hud.stage = VoiceHudStage::Confirm { command: cmd, title, detail };
                let hud_focus = hud.focus.clone();
                window.focus(&hud_focus, cx);
            }
            cx.notify();
            return;
        }
        self.execute_voice_command(cmd, window, cx);
    }

    fn open_ask_with_prompt(&mut self, title: Option<String>, prompt_text: String, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        use crate::launch::{self, Flow};
        let org = self.org.clone().ok_or("Open an org folder first to start an Ask session.")?;
        let harness = self
            .project
            .clone()
            .or_else(|| self.projects.first().map(|p| p.id.clone()))
            .ok_or("No harness is set up for this org.")?;
        let short = title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| launch::short_title(&prompt_text));
        let mut launch = self.new_launch(Flow::Ask, format!("Ask: {short}"), &org, &harness, String::new(), None);
        launch.branch = format!("ask-{}-{}", chrono::Local::now().format("%Y-%m-%d"), launch.id[..8].to_lowercase());
        let brief = launch::ask_brief(&short, &harness, &launch.harness_path, &launch.branch);
        let prompt = launch::ask_prompt(&prompt_text, &launch.branch);
        let context = launch.dir().join("context");
        let _ = std::fs::create_dir_all(&context);
        let _ = std::fs::write(
            context.join("README.md"),
            format!("# {org}\n\nGannin's org view isn't written here yet: use `gh` and the code for what the question needs.\n\nWritten {}.\n", chrono::Utc::now().to_rfc3339()),
        );
        self.start_launch(launch, &brief, &prompt, false, window, cx);
        Ok(())
    }

    fn execute_voice_command(&mut self, cmd: crate::voice_cmd::AppCommand, window: &mut Window, cx: &mut Context<Self>) {
        use crate::voice_cmd::{AppCommand, PageTarget};
        let summary = cmd.summary();
        self.voice_hud = None;
        match cmd {
            AppCommand::Navigate { page } => {
                let nav = match page {
                    PageTarget::Dashboard => Nav::Dashboard,
                    PageTarget::Inbox => Nav::Inbox,
                    PageTarget::PullRequests => Nav::PullRequests,
                    PageTarget::Issues => Nav::Issues,
                    PageTarget::Epics => Nav::Epics,
                    PageTarget::Repositories => Nav::Repositories,
                    PageTarget::Projects => Nav::Projects,
                    PageTarget::Releases => Nav::Releases,
                    PageTarget::Actions => Nav::Ci,
                    PageTarget::Everyone => Nav::Everyone,
                    PageTarget::Activity => Nav::Activity,
                    PageTarget::Standup => Nav::Standup,
                    PageTarget::WaitingOnYou => Nav::WaitingOnYou,
                    PageTarget::Schedule => Nav::SchedulePreview,
                    PageTarget::Blueprints => Nav::Blueprints,
                    PageTarget::Scans => Nav::Scans,
                    PageTarget::Sbom => Nav::Sbom,
                    PageTarget::Files => Nav::HarnessFiles,
                    PageTarget::Settings => Nav::Settings,
                };
                self.navigate(nav, false, window, cx);
                self.show_voice_toast(format!("✓ {summary}"), false, cx);
            }
            AppCommand::FilterPrs(spec) => {
                self.navigate(Nav::PullRequests, false, window, cx);
                if let Page::Prs(page) = self.current_page() {
                    page.update(cx, |prs, cx| {
                        prs.apply_voice_filter(&spec, cx);
                    });
                    self.persist(cx);
                }
                self.show_voice_toast(format!("✓ {summary}"), false, cx);
            }
            AppCommand::FilterIssues(spec) => {
                let me = self.viewer.as_ref().map(|v| v.login.clone());
                self.navigate(Nav::Issues, false, window, cx);
                if let Page::Issues(page) = self.current_page() {
                    page.update(cx, |issues, cx| {
                        issues.apply_voice_filter(&spec, me.as_deref(), cx);
                    });
                    self.persist(cx);
                }
                self.show_voice_toast(format!("✓ {summary}"), false, cx);
            }
            AppCommand::OpenIssue { number, repo } => {
                let found = self.issues.read(cx).issues_by_number(number, repo.as_deref()).into_iter().next();
                match found {
                    Some(issue) => {
                        self.navigate(Nav::Issues, false, window, cx);
                        self.push_drawer(issue, cx);
                        self.show_voice_toast(format!("✓ {summary}"), false, cx);
                    }
                    None => self.show_voice_toast(format!("Issue #{number} not found"), true, cx),
                }
            }
            AppCommand::OpenPr { number, repo } => {
                let found = self.voice_prs_by_number(number, repo.as_deref(), cx).into_iter().next();
                match found {
                    Some(pr) => {
                        self.navigate(Nav::PullRequests, false, window, cx);
                        self.open_item(
                            ItemLink {
                                id: Some(pr.id),
                                repo: pr.repo,
                                number: pr.number,
                                title: pr.title,
                                url: pr.url,
                                pull: Some(true),
                                open: Some(pr.state == PrState::Open),
                            },
                            cx,
                        );
                        self.show_voice_toast(format!("✓ {summary}"), false, cx);
                    }
                    None => self.show_voice_toast(format!("PR #{number} not found"), true, cx),
                }
            }
            AppCommand::WorkOnIssue { number, repo } => {
                let found = self.issues.read(cx).issues_by_number(number, repo.as_deref()).into_iter().next();
                match found {
                    Some(issue) => {
                        self.work_on_as(issue, None, window, cx);
                        self.show_voice_toast(format!("✓ {summary}"), false, cx);
                    }
                    None => self.show_voice_toast(format!("Issue #{number} not found"), true, cx),
                }
            }
            AppCommand::ReviewPr { number, repo } => {
                let found = self.voice_prs_by_number(number, repo.as_deref(), cx).into_iter().next();
                match found {
                    Some(pr) => {
                        self.review_pr(pr, window, cx);
                        self.show_voice_toast(format!("✓ {summary}"), false, cx);
                    }
                    None => self.show_voice_toast(format!("PR #{number} not found"), true, cx),
                }
            }
            AppCommand::FindIssue { query, work, repo } => {
                let found = self.issues.read(cx).search_issues(&query, repo.as_deref()).into_iter().next();
                match found {
                    Some(issue) if work => {
                        let label = format!("Start work on {}#{}", issue.repo, issue.number);
                        self.work_on_as(issue, None, window, cx);
                        self.show_voice_toast(format!("✓ {label}"), false, cx);
                    }
                    Some(issue) => {
                        let label = format!("Open {}#{}", issue.repo, issue.number);
                        self.navigate(Nav::Issues, false, window, cx);
                        self.push_drawer(issue, cx);
                        self.show_voice_toast(format!("✓ {label}"), false, cx);
                    }
                    None => {
                        self.execute_voice_command(
                            AppCommand::FilterIssues(crate::date_filter::IssueFilterSpec {
                                state: Some("open".into()),
                                repo,
                                search: Some(query),
                                ..Default::default()
                            }),
                            window,
                            cx,
                        );
                        return;
                    }
                }
            }
            AppCommand::FindPr { query, review, repo } => {
                let found = self.voice_search_prs(&query, repo.as_deref(), cx).into_iter().next();
                match found {
                    Some(pr) if review => {
                        let label = format!("Review {}#{}", pr.repo, pr.number);
                        self.review_pr(pr, window, cx);
                        self.show_voice_toast(format!("✓ {label}"), false, cx);
                    }
                    Some(pr) => {
                        let label = format!("Open {}#{}", pr.repo, pr.number);
                        self.navigate(Nav::PullRequests, false, window, cx);
                        self.open_item(
                            ItemLink {
                                id: Some(pr.id),
                                repo: pr.repo,
                                number: pr.number,
                                title: pr.title,
                                url: pr.url,
                                pull: Some(true),
                                open: Some(pr.state == PrState::Open),
                            },
                            cx,
                        );
                        self.show_voice_toast(format!("✓ {label}"), false, cx);
                    }
                    None => {
                        self.execute_voice_command(
                            AppCommand::FilterPrs(crate::date_filter::PrFilterSpec {
                                state: Some("open".into()),
                                repo,
                                search: Some(query),
                                ..Default::default()
                            }),
                            window,
                            cx,
                        );
                        return;
                    }
                }
            }
            AppCommand::OpenAsk { title, prompt } => match self.open_ask_with_prompt(title, prompt, window, cx) {
                Ok(()) => self.show_voice_toast(format!("✓ {summary}"), false, cx),
                Err(err) => self.show_voice_toast(err, true, cx),
            },
            AppCommand::SwitchTab { query } => {
                let q = query.to_ascii_lowercase();
                let words: Vec<&str> = q.split_whitespace().collect();
                let found = self.tabs.iter().enumerate().find_map(|(idx, tab)| {
                    let label = match tab.nav {
                        Nav::Session(id) => tab.name.clone().unwrap_or_else(|| self.session(id, cx).map(|s| s.read(cx).title(cx)).unwrap_or_default()),
                        _ => tab.name.clone().unwrap_or_else(|| format!("{:?}", tab.nav)),
                    }
                    .to_ascii_lowercase();
                    (label.contains(&q) || (!words.is_empty() && words.iter().all(|w| label.contains(w)))).then_some(idx)
                });
                match found {
                    Some(idx) => {
                        self.active = idx;
                        self.focus_current(window, cx);
                        self.show_voice_toast(format!("✓ {summary}"), false, cx);
                    }
                    None => self.show_voice_toast(format!("No open tab matching \"{query}\""), true, cx),
                }
            }
        }
        cx.notify();
    }

    fn voice_hud_overlay(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(hud) = &self.voice_hud else {
            return div().into_any_element();
        };
        let listening = hud.dictation.is_active();
        let status = hud.dictation.status();
        let level = hud.dictation.level();
        let err = hud.error.clone().or_else(|| hud.dictation.error().map(str::to_string));
        let key_hint = crate::dictate::current_command_shortcut().display();

        let body = match &hud.stage {
            VoiceHudStage::Input => div()
                .flex()
                .flex_col()
                .gap_2()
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
                                .px_2p5()
                                .py_1p5()
                                .rounded_md()
                                .border_1()
                                .border_color(if listening { theme.critical() } else { theme.selected })
                                .bg(theme.bg)
                                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "enter" {
                                        cx.stop_propagation();
                                        this.route_voice_hud(window, cx);
                                    }
                                }))
                                .child(hud.input.clone()),
                        )
                        .child(
                            crate::dictate::mic_button("voice-hud-mic", listening, status, level, true, false, theme)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.toggle_voice_hud(false, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("voice-hud-go")
                                .flex_none()
                                .h(px(26.))
                                .px_2p5()
                                .rounded_md()
                                .bg(theme.selected)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.on_selected)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.route_voice_hud(window, cx)))
                                .child("Go"),
                        )
                        .child(
                            div()
                                .id("voice-hud-talk")
                                .flex_none()
                                .h(px(26.))
                                .px_2p5()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.good())
                                .bg(theme.good().opacity(0.14))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.good())
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.good().opacity(0.24)))
                                .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Switch to two-way Talk mode so Gannin speaks back aloud".into())).into())
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    let existing = this
                                        .voice_hud
                                        .as_ref()
                                        .map(|h| h.input.read(cx).text(cx).trim().to_string())
                                        .filter(|s| !s.is_empty());
                                    this.start_voice_mode_with(existing, window, cx);
                                }))
                                .child(gpui::svg().path(crate::icons::SPEAKER).size(px(12.)).text_color(theme.good()))
                                .child("Talk"),
                        ),
                )
                .when_some(err, |d, e| d.child(div().text_xs().text_color(theme.orange()).child(e)))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.tertiary)
                        .child(format!("Try: \"show open PRs from Ian\" · \"start work on 3586\" · \"open a session and look at the logs\" · {key_hint} or Esc")),
                )
                .into_any_element(),
            VoiceHudStage::Routing(utterance) => div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(div().text_sm().text_color(theme.fg).child(format!("\"{utterance}\"")))
                .child(div().text_xs().text_color(theme.secondary).child("Understanding command…"))
                .into_any_element(),
            VoiceHudStage::Confirm { command, title, detail } => {
                let cmd = command.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).child(title.clone()))
                    .when(!detail.is_empty(), |d| d.child(div().text_xs().text_color(theme.secondary).child(detail.clone())))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("voice-hud-cancel")
                                    .h(px(26.))
                                    .px_2p5()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(theme.secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_voice_hud(window, cx)))
                                    .child("Cancel (Esc)"),
                            )
                            .child(
                                div()
                                    .id("voice-hud-confirm")
                                    .h(px(26.))
                                    .px_3()
                                    .rounded_md()
                                    .bg(theme.selected)
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.on_selected)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.execute_voice_command(cmd.clone(), window, cx)))
                                    .child("Run (Enter)"),
                            ),
                    )
                    .into_any_element()
            }
            VoiceHudStage::Pick { title, choices } => div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(theme.secondary).child(title.clone()))
                .children(choices.iter().enumerate().map(|(i, (key, label, cmd))| {
                    let cmd = cmd.clone();
                    div()
                        .id(("voice-hud-pick", i))
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.row_selected))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_or_execute_voice_command(cmd.clone(), window, cx)))
                        .child(div().flex_none().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.selected).child(format!("{}", i + 1)))
                        .child(div().flex_none().text_xs().text_color(theme.secondary).child(key.clone()))
                        .child(div().flex_1().min_w_0().text_sm().truncate().child(label.clone()))
                }))
                .into_any_element(),
        };

        div()
            .id("voice-hud-scrim")
            .track_focus(&hud.focus)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(gpui::black().opacity(0.28))
            .flex()
            .justify_center()
            .pt(px(72.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_voice_hud(window, cx);
                }),
            )
            .child(
                div()
                    .w(px(600.))
                    .max_w(px(640.))
                    .p_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(gpui::svg().path(crate::icons::MIC).size(px(14.)).text_color(if listening { theme.critical() } else { theme.selected }))
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.secondary).child("Voice Command"))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("voice-hud-close")
                                    .px_1()
                                    .text_xs()
                                    .text_color(theme.tertiary)
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(theme.fg))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_voice_hud(window, cx)))
                                    .child("×"),
                            ),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}

/// A note's or todo's PR or issue, in the front Gannin window's drawer;
/// on GitHub when no window is open.
pub fn open_link(link: &crate::links::Link, cx: &mut App) {
    let target = cx.active_window().and_then(|w| w.downcast::<Workspace>()).or_else(|| cx.windows().into_iter().find_map(|w| w.downcast::<Workspace>()));
    let shown = target.is_some_and(|window| {
        window
            .update(cx, |workspace, window, cx| {
                workspace.open_link(link, cx);
                window.activate_window();
            })
            .is_ok()
    });
    if !shown {
        if let Some(url) = link.url() {
            cx.open_url(&url);
        }
    }
}

/// Resumes an existing session for a Marra reminder/todo (by its saved
/// `session_id`, or an existing work session for its single linked issue/PR),
/// or starts a new session in the best matching Gannin window with the
/// reminder's plan, links, and notes in its brief.
pub fn open_todo_session(todo: crate::todos::Todo, cx: &mut App) {
    let windows: Vec<gpui::WindowHandle<Workspace>> = cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
    if windows.is_empty() {
        return;
    }
    let active = cx.active_window().and_then(|w| w.downcast::<Workspace>());
    let mut todo_links = crate::links::parse_all(&todo.links);
    for mention in crate::links::mentions(&todo.text) {
        if !todo_links.iter().any(|l| l.key() == mention.key()) {
            todo_links.push(mention);
        }
    }

    let pick_window_for_launch = |launch: &crate::launch::Launch, cx: &App| -> Option<gpui::WindowHandle<Workspace>> {
        windows
            .iter()
            .copied()
            .filter_map(|w| {
                w.read(cx).ok().map(|ws| {
                    let same_server = ws.folder.as_ref().and_then(|f| f.location.server.as_ref()) == launch.server.as_ref();
                    let same_org = ws.org.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&launch.org));
                    let has_harness = ws.projects.iter().any(|p| p.id.eq_ignore_ascii_case(&launch.harness_repo));
                    let is_active = active == Some(w);
                    (w, (same_server, same_org, has_harness, is_active))
                })
            })
            .max_by_key(|(_, score)| *score)
            .map(|(w, _)| w)
    };

    let remember_session = |todo_id: &str, launch_id: String, cx: &mut App| {
        let store = crate::notes::NotesStore::get(cx);
        store.update(cx, |s, cx| s.set_todo_session(todo_id, Some(launch_id), cx));
    };

    // 1. Resume the session previously started from (or linked to) this reminder.
    if let Some(session_id) = todo.session_id.as_deref() {
        for &w in &windows {
            let found = w.read(cx).ok().and_then(|ws| ws.find_open_launch(|l| l.id == session_id, cx));
            if let Some((tab_index, _)) = found {
                let _ = w.update(cx, |ws, window, cx| {
                    ws.drawers.clear();
                    ws.activate(tab_index, window, cx);
                    window.activate_window();
                });
                return;
            }
        }
        if let Some(launch) = crate::launch::saved().into_iter().find(|l| l.id == session_id) {
            if let Some(w) = pick_window_for_launch(&launch, cx) {
                let _ = w.update(cx, |ws, window, cx| {
                    ws.resume_launch(launch, window, cx);
                    window.activate_window();
                });
                return;
            }
        }
    }

    // 2. If the reminder links to a single issue or PR that already has an open
    //    or saved work session, resume that session directly.
    let gh_links: Vec<&crate::links::Link> = todo_links
        .iter()
        .filter(|l| matches!(l, crate::links::Link::Issue { .. } | crate::links::Link::Pr { .. }))
        .collect();
    if gh_links.len() == 1 {
        let link = gh_links[0];
        let matches_launch = |l: &crate::launch::Launch| -> bool {
            match link {
                crate::links::Link::Issue { repo, number } => {
                    l.flow == crate::launch::Flow::Work
                        && l.subject.as_ref().is_some_and(|s| s.repo.eq_ignore_ascii_case(repo) && s.number == *number as i64)
                }
                crate::links::Link::Pr { repo, number } => {
                    matches!(l.flow, crate::launch::Flow::Work | crate::launch::Flow::QuickChange)
                        && l.pull_requests().iter().any(|u| crate::launch::is_pull_url(u, repo, *number as i64))
                }
                crate::links::Link::Note(_) => false,
            }
        };
        for &w in &windows {
            let found = w.read(cx).ok().and_then(|ws| ws.find_open_launch(matches_launch, cx));
            if let Some((tab_index, launch_id)) = found {
                remember_session(&todo.id, launch_id, cx);
                let _ = w.update(cx, |ws, window, cx| {
                    ws.drawers.clear();
                    ws.activate(tab_index, window, cx);
                    window.activate_window();
                });
                return;
            }
        }
        let saved = match link {
            crate::links::Link::Issue { repo, number } => crate::launch::saved().into_iter().find(|l| {
                l.flow == crate::launch::Flow::Work
                    && l.subject.as_ref().is_some_and(|s| s.repo.eq_ignore_ascii_case(repo) && s.number == *number as i64)
            }),
            crate::links::Link::Pr { repo, number } => crate::launch::opened_pull(repo, *number as i64),
            crate::links::Link::Note(_) => None,
        };
        if let Some(launch) = saved {
            if let Some(w) = pick_window_for_launch(&launch, cx) {
                remember_session(&todo.id, launch.id.clone(), cx);
                let _ = w.update(cx, |ws, window, cx| {
                    ws.resume_launch(launch, window, cx);
                    window.activate_window();
                });
                return;
            }
        }
    }

    // 3. No existing session found: start a fresh reminder session in the best
    //    matching window (preferring the plan's or linked repo's harness & org).
    let hint_harness = todo.plan.as_ref().map(|p| p.harness.as_str());
    let hint_repo = gh_links.first().and_then(|l| match l {
        crate::links::Link::Issue { repo, .. } | crate::links::Link::Pr { repo, .. } => Some(repo.as_str()),
        crate::links::Link::Note(_) => None,
    });
    let hint_org = hint_harness
        .and_then(|h| h.split('/').next())
        .or_else(|| hint_repo.and_then(|r| r.split('/').next()));

    let target = windows
        .iter()
        .copied()
        .filter_map(|w| {
            w.read(cx).ok().map(|ws| {
                let matches_harness = hint_harness.is_some_and(|h| ws.projects.iter().any(|p| p.id.eq_ignore_ascii_case(h)))
                    || hint_repo.is_some_and(|r| ws.harness_for(r).is_some());
                let matches_org = hint_org.is_some_and(|o| ws.org.as_deref().is_some_and(|wo| wo.eq_ignore_ascii_case(o)));
                let has_any_harness = !ws.projects.is_empty();
                let on_server = ws.on_server();
                let is_active = active == Some(w);
                (w, (matches_harness, matches_org, has_any_harness, on_server, is_active))
            })
        })
        .max_by_key(|(_, score)| *score)
        .map(|(w, _)| w);

    if let Some(window) = target {
        let _ = window.update(cx, |workspace, window, cx| {
            workspace.start_todo_session(&todo, &todo_links, window, cx);
            window.activate_window();
        });
    }
}
