import SwiftUI
import AppKit

@main
struct GanninApp: App {
    @State private var auth: AuthStore
    @State private var orgs: OrgStore
    @State private var details: DetailStore
    @State private var database: UserDatabase
    @State private var hidden: HiddenStore
    @State private var metrics: MetricsStore
    @State private var workLog: WorkLogStore
    @State private var rdActivity: RDActivityStore
    @State private var issues: IssueStore
    @State private var projects: ProjectStore
    @State private var actions: ActionsStore
    @State private var releases: ReleaseStore
    @State private var orgConfigs: OrgConfigStore
    @State private var peopleDates: PeopleDatesStore
    @State private var bankHolidays: BankHolidayStore
    @State private var fieldNotes: FieldNotesStore
    @State private var activity: SyncActivity
    @State private var harness: HarnessStore
    @State private var team: HarnessTeamStore
    @State private var personal: PersonalAgentsStore
    @State private var sessions: SessionStore
    @State private var routines: RoutineStore
    @State private var scheduler: RoutineScheduler
    @State private var remote: RemoteHost
    @NSApplicationDelegateAdaptor private var appDelegate: GanninAppDelegate
    @AppStorage(EngineerWatch.menuBarKey) private var showsMenuBar = true

    init() {
        // Before anything reads preferences, the keychain or the store. The
        // demo build starts from its own empty folder and preferences, and
        // takes nothing from an older bundle ID.
        #if DEMO
        DemoLaunch.prepare()
        #else
        BundleMove.run()
        #endif
        SyncSettings.migrate()
        let auth = AuthStore()
        let activity = SyncActivity()
        _auth = State(initialValue: auth)
        _activity = State(initialValue: activity)
        let database = UserDatabase()
        _database = State(initialValue: database)
        let hidden = HiddenStore(database: database)
        _hidden = State(initialValue: hidden)
        let orgConfigs = OrgConfigStore(database: database)
        let peopleDates = PeopleDatesStore(database: database)
        let personal = PersonalAgentsStore(database: database)
        _personal = State(initialValue: personal)
        _orgConfigs = State(initialValue: orgConfigs)
        _peopleDates = State(initialValue: peopleDates)
        let bankHolidays = BankHolidayStore()
        _bankHolidays = State(initialValue: bankHolidays)
        let orgs = OrgStore(auth: auth, activity: activity, database: database)
        // Every project's outside repos, the same whichever project a
        // window has (the root store reads home, which lists them all).
        orgs.outsideRepos = { [weak orgConfigs] org in orgConfigs?.root.baseConfig(for: org).outsideRepos ?? [] }
        _orgs = State(initialValue: orgs)
        let details = DetailStore(auth: auth)
        _details = State(initialValue: details)
        let metrics = MetricsStore(auth: auth, activity: activity)
        _metrics = State(initialValue: metrics)
        _workLog = State(initialValue: WorkLogStore(auth: auth, activity: activity))
        _rdActivity = State(initialValue: RDActivityStore(auth: auth))
        let issues = IssueStore(auth: auth, activity: activity)
        // Every project's outside repos, as OrgStore's is set (R7's for the
        // issue history too, andrew-waters/gannin#205).
        issues.outsideRepos = { [weak orgConfigs] org in orgConfigs?.root.baseConfig(for: org).outsideRepos ?? [] }
        // The workload snapshot's own readability check for the same
        // repos, so the issue history doesn't run a second one; nil
        // (rather than an empty dictionary) until that snapshot has
        // loaded, so "nothing's unreadable" isn't confused with "nothing
        // checked yet".
        issues.unreadableOutsideRepos = { [weak orgs] org in
            guard let snapshot = orgs?.snapshot(for: org) else { return nil }
            return snapshot.unreadableRepos ?? [:]
        }
        _issues = State(initialValue: issues)
        _projects = State(initialValue: ProjectStore(auth: auth, activity: activity))
        _actions = State(initialValue: ActionsStore(auth: auth, activity: activity))
        _releases = State(initialValue: ReleaseStore(auth: auth, activity: activity))
        let harness = HarnessStore(auth: auth)
        _harness = State(initialValue: harness)
        harness.onPullRequestOpened = { repo, url, note in EngineerWatch.shared.notifyPullRequestOpened(repo: repo, url: url, note: note) }
        // Team data from the harness, for orgs that have one.
        let team = HarnessTeamStore(harness: harness)
        team.harnesses = { [weak orgConfigs] org in orgConfigs?.harnesses(for: org) ?? [] }
        orgConfigs.team = team
        peopleDates.team = team
        let fieldNotes = FieldNotesStore()
        fieldNotes.team = team
        _fieldNotes = State(initialValue: fieldNotes)
        _team = State(initialValue: team)
        // Checkouts set when an org had one harness, now that it can have several.
        for (org, config) in orgConfigs.configs {
            if let primary = config.harness { SessionStore.migrateHarnessPaths(org: org, primary: primary.repo) }
        }
        // Harnesses the old list of projects named become projects.
        orgConfigs.adoptProjects()
        let sessions = SessionStore(harness: harness)
        _sessions = State(initialValue: sessions)
        GanninAppDelegate.sessions = sessions
        // A font picked in Settings > General reaches every terminal already running.
        EditorFontStore.shared.onChange = { [weak sessions] font in sessions?.applyEditorFont(font) }
        sessions.api = { [weak auth] in auth?.api }
        sessions.viewerLogin = { [weak auth] in auth?.viewer?.login }
        // GitHub drops you from a PR's requested reviewers once you review it. The workload's
        // copy says so now, and review requests are fetched again, so the Inbox doesn't keep
        // the PR as waiting on you until the next refresh.
        sessions.onReviewPosted = { [weak auth, weak orgs] reference, event in
            if let me = auth?.viewer?.login {
                let state = ["APPROVE": "APPROVED", "REQUEST_CHANGES": "CHANGES_REQUESTED"][event] ?? "COMMENTED"
                orgs?.updatePullRequest(reference.id, org: reference.org) { pr in
                    pr.requestedReviewers.removeAll { $0.login == me }
                    pr.reviewRequestedAt[me] = nil
                    pr.reviewStates = (pr.reviewStates ?? [:]).merging([me: state]) { _, new in new }
                    pr.reviewedAt = (pr.reviewedAt ?? [:]).merging([me: .now]) { _, new in new }
                }
            }
            Task { await EngineerWatch.shared.check() }
        }
        sessions.extraReviewers = { [weak orgConfigs] session in
            guard let repo = session.harnessRepo else { return [] }
            return orgConfigs?.harnesses(for: session.org).first { $0.repo == repo }?.enabledExtraReviewers ?? []
        }
        sessions.holdsOff = { [weak auth] in auth?.shouldHoldOff ?? false }
        sessions.agentWorkflows = { [weak team, weak personal] org, setup in
            WorkflowLibrary(team: team?.data(for: org, in: setup).agentWorkflows ?? AgentWorkflows(),
                            personal: personal?.workflows(org: org, project: setup.repo) ?? AgentWorkflows())
        }
        sessions.personalSpecialists = { [weak personal] org in personal?.specialists(org: org) ?? [:] }
        sessions.harnessSetup = { [weak orgConfigs] org, repo in orgConfigs?.config(for: org).harness(repo: repo) }
        // An Ask's org data, written when it starts or resumes.
        sessions.orgContext = { [weak orgs, weak metrics, weak issues, weak orgConfigs, weak harness, weak peopleDates, weak hidden] org, repo in
            guard let orgs, let metrics, let issues, let orgConfigs, let harness, let peopleDates, let hidden else { return [:] }
            return OrgContext.files(org: org, harnessRepo: repo, orgs: orgs, metrics: metrics, issues: issues, configs: orgConfigs,
                                    harness: harness, peopleDates: peopleDates, hidden: hidden)
        }
        // The demo build runs nothing in the background: no PR watching,
        // update checks, review requests or routines.
        let demo = NetworkGate.isSealed
        if !demo { sessions.watchPullRequests() }
        // Review workflow runs left unfinished when Gannin last quit.
        if !demo { sessions.resumeReviewRuns() }
        // Sparkle starts checking now, not when a menu is first built.
        if !demo { _ = Updater.shared }
        let watch = EngineerWatch.shared
        watch.api = { [weak auth] in auth?.api }
        // Review with Claude from the menu bar or a notification: in the
        // harness of the project with the PR's repo, else the PR on GitHub.
        watch.startReview = { [weak sessions, weak orgConfigs] reference in
            guard let sessions, let orgConfigs, let place = SessionStore.requestedReviewHarness(of: reference, configs: orgConfigs) else {
                NSWorkspace.shared.open(reference.url)
                return
            }
            Task {
                let session = await sessions.startReview(of: reference, harness: place.setup, harnessPath: place.path)
                if let openWindow = GanninAppDelegate.openWindow { sessions.show(session.id, with: openWindow) }
            }
        }
        // Auto review: a request found starts a review in the background, in
        // the harness of the project with the PR's repo, when it's on for
        // that org, or waits for a review window (`sessions.reviewGate`).
        watch.autoReview = { [weak sessions, weak orgConfigs] reference in
            guard let sessions, let orgConfigs else { return .later }
            return await sessions.autoReview(reference, configs: orgConfigs)
        }
        watch.checkWatched = { [weak sessions] in
            sessions?.remindApprovals()
            await sessions?.checkWatchedReviews()
        }
        watch.holdsOff = { [weak auth] in auth?.shouldHoldOff ?? false }
        if !demo { watch.start() }
        // Routines: sessions started by themselves on a schedule, and the
        // agent queue drained in its windows.
        let routines = RoutineStore()
        _routines = State(initialValue: routines)
        sessions.routines = routines
        let scheduler = RoutineScheduler(store: routines)
        _scheduler = State(initialValue: scheduler)
        // Each region's holidays asked for once a year a launch, so a failed
        // fetch isn't tried again every tick.
        var holidaysAsked: Set<String> = []
        scheduler.workingDays = { [weak orgConfigs, weak bankHolidays] org in
            guard let orgConfigs, let bankHolidays else { return RoutineSchedule.everyWeekday }
            let week = orgConfigs.baseConfig(for: org).week
            let year = Calendar.current.component(.year, from: .now)
            if let region = week.holidays, holidaysAsked.insert("\(region.country) \(region.subdivision ?? "") \(year)").inserted {
                Task { await bankHolidays.load([region], years: year...(year + 1)) }
            }
            let calendar = bankHolidays.calendar(week: week, region: week.holidays, years: year...(year + 1))
            return { calendar.isWorkingDay($0) }
        }
        scheduler.start = { [weak sessions, weak orgConfigs, weak issues, weak details, weak auth] routine, issue, run in
            guard let sessions, let orgConfigs, let issues, let details else { return .failed("Gannin is closing.") }
            return await sessions.startRoutine(routine, issue: issue, run: run, configs: orgConfigs, issues: issues, details: details, login: auth?.viewer?.login)
        }
        scheduler.watch = { [weak sessions] in sessions?.watchRoutineRuns() }
        // Review windows: the signed-in person's, or this Mac's own.
        // Nil until they're known, so nothing starts on an empty list just
        // after launch.
        let reviewWindows: (String) -> [Routine]? = { [weak routines, weak auth, weak peopleDates] org in
            guard let routines, let peopleDates else { return nil }
            return ReviewWindowBook(org: org, login: auth?.viewer?.login, routines: routines, people: peopleDates).windowsIfKnown
        }
        sessions.reviewGate = { [weak sessions, weak routines, weak scheduler] org in
            guard let sessions, let routines, let scheduler else { return .start(limit: AutoReview.maxRunning) }
            return ReviewGate.decide(
                now: .now, windows: reviewWindows(org), running: sessions.automaticReviewsRunning + scheduler.reviewsStarting,
                paused: routines.isPaused, isWorkingDay: scheduler.workingDays(org)
            )
        }
        scheduler.reviewWindows = reviewWindows
        scheduler.runningReviews = { [weak sessions] in sessions?.automaticReviewsRunning ?? 0 }
        // Passed over while its review is busy or still being started (a
        // hand-started review building its sandbox, say), so it neither
        // holds up the queue nor is tried every tick.
        scheduler.reviewReady = { [weak sessions] review in
            guard let sessions else { return true }
            if sessions.startingReviews[review.pullRequest.id] != nil { return false }
            guard let lookAgain = review.lookAgain else { return true }
            return !sessions.isBusyForLookAgain(lookAgain.session)
        }
        scheduler.startReview = { [weak sessions, weak orgConfigs] review, _ in
            guard let sessions, let orgConfigs else { return .failed("Gannin is closing.") }
            // Dismissed requests are never reviewed automatically.
            let requested = watch.checkedAt == nil ? nil : Set(watch.waitingReviews.map(\.id))
            return await sessions.startQueuedReview(review, configs: orgConfigs, requested: requested)
        }
        if !demo { scheduler.begin() }
        // iPhones that can see and answer sessions, when Settings › Remote has it on.
        let remote = RemoteHost(
            store: sessions,
            reviewRequests: .live(store: sessions, watch: watch, configs: orgConfigs),
            ownPullRequests: RemoteOwnPullRequests(orgs: orgs, hidden: hidden, configs: orgConfigs, details: details, auth: auth),
            ownIssues: RemoteOwnIssues(orgs: orgs, issues: issues, configs: orgConfigs, sessions: sessions, details: details, harness: harness, auth: auth),
            security: KeychainTransportSecurity()
        )
        _remote = State(initialValue: remote)
        if !demo { remote.apply() }
        TabMenuRename.shared.install()
    }

    var body: some Scene {
        // The main window. Each window (or tab) keeps its own org, section and
        // window of days in scene storage, so they're independent.
        WindowGroup(id: "main") {
            RootView()
                .joinsRequestedTab()
                .capturesOpenWindow()
                .environment(fieldNotes)
                .environment(actions)
                .environment(releases)
                .environment(auth)
                .environment(orgs)
                .environment(details)
                .environment(hidden)
                .environment(metrics)
                .environment(workLog)
                .environment(rdActivity)
                .environment(issues)
                .environment(projects)
                .environment(orgConfigs)
                .environment(harness)
                .environment(team)
                .environment(personal)
                .environment(peopleDates)
                .environment(bankHolidays)
                .environment(activity)
                .environment(database)
                .environment(sessions)
                .environment(routines)
                .environment(scheduler)
        }
        .defaultSize(width: 1280, height: 800)
        .commands {
            CommandGroup(after: .appInfo) {
                CheckForUpdatesCommand()
                SetUpHarnessCommand()
            }
            // ⌘N is New Issue; New Window moves to ⌥⌘N, as Mail's does.
            CommandGroup(replacing: .newItem) {
                NewIssueCommand()
                NewWindowCommand()
                NewTabCommand()
                RenameTabCommand()
            }
            CommandGroup(before: .sidebar) {
                CommandPaletteCommand()
                Divider()
            }
            SessionCommands(sessions: sessions)
            PlanningQuestionCommands()
            // Help › Gannin Help opens the user docs on gannin.ai.
            CommandGroup(replacing: .help) {
                Button("Gannin Help") { NSWorkspace.shared.open(GanninHelp.url) }
                    .keyboardShortcut("?", modifiers: .command)
            }
        }

        // A PR opened from the work log; one window per PR.
        WindowGroup("Pull Request", for: PullRequestReference.self) { $reference in
            if let reference {
                PullRequestWindow(reference: reference)
                    .commandPaletteOpeningInMainWindow()
                    .environment(sessions)
                    .environment(routines)
                    .environment(scheduler)
                    .environment(bankHolidays)
                    .environment(actions)
                    .environment(releases)
                    .environment(auth)
                    .environment(orgs)
                    .environment(details)
                    .environment(hidden)
                    .environment(metrics)
                    .environment(workLog)
                    .environment(rdActivity)
                    .environment(issues)
                    .environment(projects)
                    .environment(orgConfigs)
                    .environment(harness)
                    .environment(team)
                    .environment(personal)
                .environment(personal)
                    .environment(activity)
            }
        }
        .defaultSize(width: 560, height: 720)

        // Claude's explanation of a PR, a window of its own so it can sit
        // beside the PR while reading it.
        WindowGroup(id: ExplainPullRequestButton.windowID, for: ExplainPullRequestRequest.self) { $request in
            if let request {
                ExplainPullRequestWindow(reference: request.reference, walkthrough: request.walkthrough)
                    .commandPaletteOpeningInMainWindow()
            }
        }
        .defaultSize(width: 640, height: 480)

        // An issue opened from the issue metrics; one window per issue, the
        // issue on the left and its board fields on the right.
        WindowGroup("Issue", for: IssueReference.self) { $reference in
            if let reference {
                IssueWindow(reference: reference)
                    .commandPaletteOpeningInMainWindow()
                    .environment(actions)
                    .environment(releases)
                    .environment(auth)
                    .environment(orgs)
                    .environment(details)
                    .environment(hidden)
                    .environment(metrics)
                    .environment(workLog)
                    .environment(rdActivity)
                    .environment(issues)
                    .environment(projects)
                    .environment(orgConfigs)
                    .environment(harness)
                    .environment(team)
                    .environment(personal)
                .environment(personal)
                    .environment(activity)
                    .environment(sessions)
                    .environment(routines)
                    .environment(scheduler)
                    .environment(bankHolidays)
            }
        }
        .defaultSize(width: 1080, height: 960)
        .windowResizability(.contentMinSize)

        // Claude Code sessions, a tab each: the terminal, and the issue's
        // board fields or the worktrees' changes beside it. The terminals
        // outlive their tabs and the window.
        Window("Claude Code", id: SessionStore.windowID) {
            SessionsWindow()
                .commandPaletteOpeningInMainWindow()
                .capturesOpenWindow()
                .showsQuestionMenu()
                .environment(sessions)
                .environment(metrics)
                .environment(workLog)
                .environment(rdActivity)
                .environment(actions)
                .environment(releases)
                .environment(orgs)
                .environment(auth)
                .environment(issues)
                .environment(details)
                .environment(orgConfigs)
                .environment(harness)
                .environment(team)
                .environment(personal)
                .environment(projects)
                .environment(routines)
                .environment(scheduler)
                .environment(bankHolidays)
        }
        .defaultSize(width: 1280, height: 820)
        // The window can't be smaller than `SessionsWindow`'s own minimum, so a
        // saved frame below it isn't grown during layout.
        .windowResizability(.contentMinSize)

        // What you need to act on, from the menu bar.
        MenuBarExtra(isInserted: $showsMenuBar) {
            EngineerMenu()
                .environment(sessions)
                .environment(orgConfigs)
        } label: {
            MenuBarLabel(sessions: sessions)
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView()
                .environment(actions)
                .environment(releases)
                .environment(auth)
                .environment(orgs)
                .environment(metrics)
                .environment(issues)
                .environment(workLog)
                .environment(rdActivity)
                .environment(projects)
                .environment(details)
                .environment(bankHolidays)
                .environment(peopleDates)
                .environment(orgConfigs)
                .environment(harness)
                .environment(team)
                .environment(personal)
                .environment(hidden)
                .environment(database)
                .environment(sessions)
                .environment(remote)
        }
    }
}

struct RootView: View {
    @Environment(AuthStore.self) private var auth
    @Environment(DetailStore.self) private var details
    @Environment(WorkLogStore.self) private var workLog
    @Environment(IssueStore.self) private var issues
    @Environment(ProjectStore.self) private var projects
    @Environment(ActionsStore.self) private var actions
    @Environment(ReleaseStore.self) private var releases
    @Environment(HarnessStore.self) private var harness

    var body: some View {
        Group {
            if auth.isLoadingToken {
                // Neither screen is right until the keychain has answered.
                Color.clear
            } else if auth.isSignedIn {
                MainView()
            } else {
                SignInView()
            }
        }
        .task {
            await auth.loadToken()
            await auth.validate()
        }
        .onChange(of: auth.isSignedIn) {
            if !auth.isSignedIn {
                details.clear()
                workLog.clear()
                issues.clear()
                projects.clear()
                actions.clear()
                releases.clear()
                harness.clear()
            }
        }
    }
}
