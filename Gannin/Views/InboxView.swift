import SwiftUI

/// A section of the Inbox, each turned on or off from its Show menu (per org,
/// on this Mac). The first four are on until turned off; the rest are there
/// for those who want them.
enum InboxSection: String, CaseIterable, Identifiable {
    case approvals = "Ready for your approval"
    case sessions = "Claude Code"
    case catchUp = "While you were away"
    case reviews = "Needs your review"
    case changed = "Changed since your review"
    case pullRequests = "Your pull requests"
    case issues = "Your issues"
    case opened = "Issues you opened"
    case plans = "Your harness plans"
    case uncategorised = "Uncategorised investments"

    var id: Self { self }

    var isOnByDefault: Bool {
        switch self {
        case .approvals, .sessions, .catchUp, .reviews, .changed, .pullRequests, .issues: true
        case .opened, .plans, .uncategorised: false
        }
    }

    var help: String {
        switch self {
        case .approvals: "Review requests Claude would approve, on the PR as it is with nothing in the way: look over the review and approve. Team blockers, so first"
        case .sessions: "Claude Code sessions waiting on you"
        case .catchUp: "Comments, commits and automatic reviews on PRs Claude reviewed, since you last opened each review"
        case .reviews: "PRs you've been asked to review, longest waiting first"
        case .changed: "PRs you asked changes of that have new commits or replies since"
        case .pullRequests: "Your open PRs and where each stands"
        case .issues: "Open issues assigned to you, in progress first"
        case .opened: "Open issues you opened that aren't assigned to you"
        case .plans: "Harness plans you own that aren't done"
        case .uncategorised: "Open issues, and those completed in the window, with no investment category"
        }
    }

    /// Those on the Mac only (Claude Code) left out elsewhere.
    static var available: [InboxSection] {
        allCases
    }
}

/// What's waiting on you in the org, as one table in sections, those you've
/// turned on (`InboxSection`): on the Mac the Claude Code sessions waiting on
/// you, then PRs you've been asked to review (longest waiting first), your
/// own open PRs and where each stands, the issues assigned to you (in
/// progress first), and if you want them, issues you opened, your harness
/// plans and the uncategorised investments. PRs show their checks; clicking
/// a row opens it in the drawer.
struct InboxView: View {
    @Environment(AuthStore.self) private var auth
    @Environment(IssueStore.self) private var issueStore
    @Environment(DetailStore.self) private var details
    @Environment(OrgConfigStore.self) private var configs
    @Environment(HarnessStore.self) private var harness
    @Environment(HiddenStore.self) private var hidden
    @Environment(\.navigate) private var navigate
    @Environment(\.openWindow) private var openWindow
    @Environment(SessionStore.self) private var sessions
    @SceneStorage(MetricsStore.windowKey) private var windowDays = MetricsStore.defaultWindowDays

    let org: String
    let workload: Workload

    @State private var selection: Set<String> = []
    /// Applied within each section; empty keeps each section's own order.
    @State private var sortOrder: [KeyPathComparator<InboxRow>] = []
    /// Column order, widths and which are hidden, on this Mac.
    @AppStorage("inboxColumns") private var storedColumns = Data()
    /// The sections turned on, as raw values, comma separated; empty for
    /// those on by default.
    @AppStorage private var storedSections: String
    /// Every section in the order you've put them, comma separated; empty
    /// for the usual order.
    @AppStorage private var storedOrder: String
    @State private var search = ""
    @State private var isArranging = false
    /// The merged PR's review waiting on Finish Review's confirmation.
    @State private var finishing: UUID?

    init(org: String, workload: Workload) {
        self.org = org
        self.workload = workload
        _storedSections = AppStorage(wrappedValue: "", "inboxSections.\(org)")
        _storedOrder = AppStorage(wrappedValue: "", "inboxSectionOrder.\(org)")
    }

    /// The sections in your order, any added since at the end, except
    /// Ready for your approval, which goes first until you move it.
    private var order: [InboxSection] {
        let saved = storedOrder.split(separator: ",").compactMap { InboxSection(rawValue: String($0)) }.filter(InboxSection.available.contains)
        let added = InboxSection.available.filter { !saved.contains($0) }
        return added.filter { $0 == .approvals } + saved + added.filter { $0 != .approvals }
    }

    private var shown: Set<InboxSection> {
        guard !storedSections.isEmpty else { return Set(InboxSection.allCases.filter(\.isOnByDefault)) }
        var sections = Set(storedSections.split(separator: ",").compactMap { InboxSection(rawValue: String($0)) })
        // Sections chosen before it was added: shown until you say.
        if !UserDefaults.standard.bool(forKey: "inboxSectionsKnowApprovals.\(org)") { sections.insert(.approvals) }
        return sections
    }

    private func show(_ section: InboxSection, _ isOn: Bool) {
        var sections = shown
        if isOn { sections.insert(section) } else { sections.remove(section) }
        UserDefaults.standard.set(true, forKey: "inboxSectionsKnowApprovals.\(org)")
        storedSections = InboxSection.allCases.filter(sections.contains).map(\.rawValue).joined(separator: ",")
    }

    var body: some View {
        if let login = auth.viewer?.login {
            let inbox = Inbox(login: login, workload: workload, history: issueStore.history(for: org), workflow: configs.config(for: org).workflow, isFinished: sessions.isFinishedReview)
            let sections = sections(inbox)
            VStack(spacing: 0) {
                bar
                Divider()
                table(sections)
            }
            .confirmationDialog("Finish this review?", isPresented: Binding(get: { finishing != nil }, set: { if !$0 { finishing = nil } }), presenting: finishing) { id in
                Button("Finish Review") {
                    // Opening the review marks its news seen, which is what takes the row out.
                    sessions.activity.markSeen(session: id)
                    Task { await sessions.archiveReview(id) }
                }
            } message: { _ in
                Text("The reviewer is ended and its checkout removed. The review, your decisions and comments stay in Agents › Reviews, to read again or resume.")
            }
            .task(id: org) { await issueStore.sync(org, windowDays: MetricsWindow(code: windowDays).syncDays()) }
            // Checks finishing don't touch a PR's updatedAt, so running or
            // unknown ones are asked for; the detail store re-asks pending
            // ones after a couple of minutes. A PR with no detail yet is
            // asked for too: its branches and description say whether it is
            // stacked with another (`stackNotes`).
            .task(id: (inbox.reviews.map(\.pr) + inbox.changed.map(\.pr) + inbox.pullRequests).map(\.id)) {
                for pr in inbox.reviews.map(\.pr) + inbox.changed.map(\.pr) + inbox.pullRequests where pr.checks == nil || pr.checks == .pending || pr.checks == .expected || details.detail(for: pr.id) == nil {
                    await details.load(pr.id, org: org, updatedAt: pr.updatedAt)
                }
            }
        } else {
            ContentUnavailableView("Not signed in", systemImage: "tray")
        }
    }

    /// Search across the sections, and which sections show, in what order.
    private var bar: some View {
        HStack(spacing: 8) {
            FilterSearchField(text: $search, prompt: "Title, number, state or person")
            Spacer(minLength: 0)
            Button {
                isArranging = true
            } label: {
                Label("Sections", systemImage: "list.bullet.rectangle")
            }
            .help("Choose which sections show, and their order")
            .popover(isPresented: $isArranging, arrowEdge: .bottom) { arrangement }
        }
        .controlSize(.small)
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    /// Every section with a tick to show it; drag to reorder.
    private var arrangement: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Sections").font(.headline)
            List {
                ForEach(order) { section in
                    HStack(spacing: 8) {
                        Toggle(isOn: Binding(get: { shown.contains(section) }, set: { show(section, $0) })) {
                            Text(section.rawValue)
                        }
                        .checkboxToggle()
                        .help(section.help)
                        Spacer(minLength: 8)
                        Image(systemName: "line.3.horizontal").foregroundStyle(.tertiary)
                    }
                }
                .onMove { from, to in
                    var sections = order
                    sections.move(fromOffsets: from, toOffset: to)
                    storedOrder = sections.map(\.rawValue).joined(separator: ",")
                }
            }
            .listStyle(.plain)
            .frame(height: CGFloat(order.count) * 30 + 8)
            HStack {
                Text("Drag to reorder.").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Usual Sections") {
                    storedSections = ""
                    storedOrder = ""
                }
                .disabled(storedSections.isEmpty && storedOrder.isEmpty)
            }
        }
        .padding(14)
        .frame(width: 320)
    }

    /// Rows matching the search, every word in the title, number, state or a
    /// person's name.
    private func matches(_ row: InboxRow) -> Bool {
        let words = search.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !words.isEmpty else { return true }
        let fields = [row.title, row.reference, row.state] + row.people.flatMap { [$0.login, $0.displayName] }
        return words.allSatisfy { word in fields.contains { $0.localizedCaseInsensitiveContains(word) } }
    }

    private func table(_ sections: [(title: String, rows: [InboxRow])]) -> some View {
        Table(of: InboxRow.self, selection: $selection, sortOrder: $sortOrder, columnCustomization: TableColumnStore.binding($storedColumns)) {
            TableColumn("Title", value: \.title) { row in
                HStack(spacing: 8) {
                    Circle().fill(row.tint).frame(width: 8, height: 8)
                    Text(row.title).lineLimit(1)
                    if let stack = row.stack {
                        Image(systemName: "square.stack.3d.up")
                            .foregroundStyle(.secondary)
                            .help(stack)
                    }
                }
                .help(row.title)
            }
            .width(min: 220, ideal: 420)
            .customizationID("title")
            TableColumn("Claude") { row in
                if case .pullRequest(let id) = row.page {
                    ClaudeReviewBadge(sessions: sessions, pullRequestID: id)
                }
            }
            .width(min: 60, ideal: 110)
            .customizationID("claude")
            TableColumn("Repository", value: \.repoName) { row in
                Text(verbatim: row.repoName).foregroundStyle(.secondary)
            }
            .width(min: 60, ideal: 100)
            .customizationID("repository")
            TableColumn("Number", value: \.numberSort) { row in
                Text(verbatim: row.number.map { "#\($0)" } ?? "").foregroundStyle(.secondary).monospacedDigit()
            }
            .width(min: 50, ideal: 70)
            .customizationID("number")
            TableColumn("Who", value: \.whoSort) { row in
                if let pr = row.reviewersOf {
                    ReviewerStack(pr: pr)
                } else {
                    AvatarStack(people: row.people)
                        .help(row.people.map(\.displayName).joined(separator: ", "))
                }
            }
            .width(min: 50, ideal: 70)
            .customizationID("who")
            TableColumn("Checks", value: \.checksSort) { row in
                if let checks = row.checks { ChecksBadge(state: checks) }
            }
            .width(min: 60, ideal: 90)
            .customizationID("checks")
            TableColumn("State", value: \.state) { row in
                HStack(spacing: 4) {
                    FlagBadge(flags: row.flags)
                    Text(row.state).foregroundStyle(row.stateColor).lineLimit(1)
                }
                .help(row.state)
            }
            .width(min: 100, ideal: 200)
            .customizationID("state")
            TableColumn("Since", value: \.sinceSort) { row in
                SinceCell(row: row)
            }
            .width(min: 70, ideal: 100)
            .customizationID("since")
            TableColumn("Size", value: \.sizeSort) { row in
                if let size = row.size {
                    LinesText(added: size.added, removed: size.removed)
                }
            }
            .width(min: 70, ideal: 90)
            .customizationID("size")
        } rows: {
            ForEach(sections, id: \.title) { section in
                Section("\(section.title) (\(section.rows.count))") {
                    // Sorted within the section, so they stay apart.
                    ForEach(sortOrder.isEmpty ? section.rows : section.rows.sorted(using: sortOrder)) { TableRow($0) }
                }
            }
        }
        .contextMenu(forSelectionType: String.self) { ids in
            if let row = sections.flatMap(\.rows).first(where: { ids.contains($0.id) }), let page = row.page {
                OpenElsewhereItems(page)
                if ids.count == 1, let review = row.finishableReview {
                    Divider()
                    Button("Finish Review…") { finishing = review }
                }
                if ids.count == 1, let review = row.dismissableApproval {
                    Divider()
                    Button("Dismiss Approval") { sessions.dismissApproval(review) }
                }
            }
        } primaryAction: { ids in
            guard let row = sections.flatMap(\.rows).first(where: { ids.contains($0.id) }) else { return }
            open(row)
        }
    }

    private func open(_ row: InboxRow) {
        if let session = row.session {
            sessions.show(session, with: openWindow)
            return
        }
        if let page = row.page { navigate?(page) }
    }

    private func sections(_ inbox: Inbox) -> [(title: String, rows: [InboxRow])] {
        var sections: [(title: String, rows: [InboxRow])] = []
        let shown = shown
        // Claude would approve: first, and out of Needs your review.
        let login = auth.viewer?.login
        let approvals = shown.contains(.approvals) ? sessions.approvalQueue(in: workload.openPullRequests, login: login) : []
        let approving = Set(approvals.map(\.pr.id))
        let stacks = stackNotes(inbox.reviews.map(\.pr) + inbox.changed.map(\.pr) + inbox.pullRequests + approvals.map(\.pr))
        if !approvals.isEmpty {
            sections.append((InboxSection.approvals.rawValue, approvals.map { pr, session, askedAt in
                // GitHub stops listing you as asked once you've reviewed it, even as a comment.
                let asked = pr.requestedReviewers.contains { $0.login == login }
                return InboxRow(
                    id: "approve-\(pr.id)", title: pr.title, reference: Self.number(pr.repo, pr.number),
                    people: pr.author.map { [$0] } ?? [], checks: checks(pr),
                    state: sessions.approvalState(session), stateColor: ChartPalette.good,
                    tint: ChartPalette.good, since: askedAt, sinceLabel: asked ? "Asked" : "Reviewed", size: (pr.additions, pr.deletions),
                    page: .pullRequest(pr.id), session: session.id, dismissableApproval: session.id, stack: stacks[pr.id]
                )
            }))
        }
        let waiting = sessions.sessions(for: org).filter { [.needsYou, .idle].contains(sessions.state($0.id)) }
        if shown.contains(.sessions), !waiting.isEmpty {
            sections.append(("Claude Code", waiting.map { session in
                let state = sessions.state(session.id)
                return InboxRow(
                    id: "session-\(session.id)", title: session.issue.title, reference: session.repo,
                    people: [], checks: nil, state: state.label, stateColor: state == .needsYou ? .orange : .secondary,
                    tint: state.color, since: nil, sinceLabel: "", size: nil, page: nil, session: session.id
                )
            }))
        }
        let news = sessions.activity.unseen(org: org)
        if shown.contains(.catchUp), !news.isEmpty {
            sections.append((InboxSection.catchUp.rawValue, news.compactMap { item in
                guard let pr = item.events.last?.pullRequest else { return nil }
                let failed = item.events.contains { $0.kind == .failed }
                let merged = item.events.contains { $0.kind == .stopped && $0.text == ReviewEvent.mergedText }
                return InboxRow(
                    id: "news-\(item.session)", title: pr.title, reference: Self.number(pr.repo, pr.number),
                    people: [], checks: nil, state: ReviewActivity.summary(item.events), stateColor: failed ? .orange : .secondary,
                    tint: failed ? .orange : ChartPalette.blue, since: item.events.first?.at, sinceLabel: "Since", size: nil,
                    page: .pullRequest(pr.id), session: item.session, finishableReview: merged ? item.session : nil
                )
            }))
        }
        if shown.contains(.reviews) { sections.append((InboxSection.reviews.rawValue, inbox.reviews.filter { !approving.contains($0.pr.id) }.map { item in
            let requested = item.pr.isDraft ? "Draft, review requested" : "Review requested"
            let others = Inbox.otherReviews(item.pr, excluding: auth.viewer?.login)
            return InboxRow(
                id: "review-\(item.pr.id)", title: item.pr.title, reference: Self.number(item.pr.repo, item.pr.number),
                people: item.pr.author.map { [$0] } ?? [], checks: checks(item.pr),
                state: others.isEmpty ? requested : "\(requested), \(others)", stateColor: .secondary,
                tint: ChartPalette.blue, since: item.askedAt, sinceLabel: "Asked", size: (item.pr.additions, item.pr.deletions),
                page: .pullRequest(item.pr.id), stack: stacks[item.pr.id]
            )
        })) }
        if shown.contains(.changed), let login = auth.viewer?.login { sections.append((InboxSection.changed.rawValue, inbox.changed.map { item in
            InboxRow(
                id: "changed-\(item.pr.id)", title: item.pr.title, reference: Self.number(item.pr.repo, item.pr.number),
                people: item.pr.author.map { [$0] } ?? [], checks: checks(item.pr),
                state: changedState(item.pr, login: login), stateColor: .secondary,
                tint: ChartPalette.blue, since: item.askedAt, sinceLabel: "Changed", size: (item.pr.additions, item.pr.deletions),
                page: .pullRequest(item.pr.id), stack: stacks[item.pr.id]
            )
        })) }
        if shown.contains(.pullRequests) { sections.append((InboxSection.pullRequests.rawValue, inbox.pullRequests.map { pr in
            let standing = Inbox.standing(pr, needsReview: configs.config(for: org).needsReview(pr.repo))
            return InboxRow(
                id: "pr-\(pr.id)", title: pr.title, reference: Self.number(pr.repo, pr.number),
                people: pr.requestedReviewers + pr.reviewers.filter { reviewer in !pr.requestedReviewers.contains { $0.login == reviewer.login } },
                checks: checks(pr), state: standing.text, stateColor: standing.tone.color,
                tint: standing.tone.color, since: pr.updatedAt, sinceLabel: "Last updated", size: (pr.additions, pr.deletions),
                page: .pullRequest(pr.id), reviewersOf: pr, stack: stacks[pr.id]
            )
        })) }
        if shown.contains(.issues) { sections.append((InboxSection.issues.rawValue, inbox.issues.map { item in
            InboxRow(
                id: "issue-\(item.record.id)", title: item.record.title, reference: Self.number(item.record.repo, item.record.number),
                people: [], checks: nil,
                state: item.status,
                stateColor: item.inProgress ? .primary : .secondary,
                tint: item.inProgress ? ChartPalette.blue : .secondary.opacity(0.4),
                since: item.movedAt, sinceLabel: "Last moved",
                size: nil, page: .issueReference(IssueReference(org: org, record: item.record)), flags: item.signals.flags
            )
        })) }
        if shown.contains(.opened) { sections.append((InboxSection.opened.rawValue, opened.map(issueRow))) }
        if shown.contains(.plans) { sections.append((InboxSection.plans.rawValue, plans)) }
        if shown.contains(.uncategorised) { sections.append((InboxSection.uncategorised.rawValue, uncategorised.map(issueRow))) }
        // In your order, narrowed by the search (empty ones go while searching).
        let order = order
        return sections
            .map { ($0.title, $0.rows.filter(matches)) }
            .filter { search.isEmpty || !$0.1.isEmpty }
            .sorted { a, b in
                (InboxSection(rawValue: a.0).flatMap(order.firstIndex) ?? 99) < (InboxSection(rawValue: b.0).flatMap(order.firstIndex) ?? 99)
            }
    }

    // MARK: Sections you can turn on

    /// The issue history's issues as the workload sees them: excluded repos
    /// and hidden ones left out.
    private var historyIssues: [IssueRecord] {
        let excluded = configs.config(for: org).repoExclusion
        return (issueStore.history(for: org).map { Array($0.issues.values) } ?? [])
            .filter { !excluded.contains($0.repo) && !hidden.keys.contains($0.id) }
    }

    /// Open issues you opened, newest first, less those assigned to you
    /// (they're under Your issues).
    private var opened: [IssueRecord] {
        guard let login = auth.viewer?.login else { return [] }
        return historyIssues
            .filter { $0.isOpen && $0.author == login && !$0.assignees.contains(login) }
            .sorted { $0.createdAt > $1.createdAt }
    }

    /// Open issues, and those completed in the window, that no investment
    /// category takes, as the Investments page counts them: open ones first.
    private var uncategorised: [IssueRecord] {
        let config = configs.config(for: org).investmentConfig
        let issues = issueStore.history(for: org)?.issues ?? [:]
        let since = MetricsWindow(code: windowDays).interval().start
        return historyIssues
            .filter { $0.isOpen || (!$0.isNotPlanned && ($0.closedAt ?? .distantPast) >= since) }
            .filter { config.categorise($0, parent: $0.parentID.flatMap { issues[$0] }) == nil }
            .sorted { a, b in
                if a.isOpen != b.isOpen { return a.isOpen }
                return (a.closedAt ?? a.createdAt) > (b.closedAt ?? b.createdAt)
            }
    }

    /// Plans in the harness you own that aren't done or abandoned, newest first.
    private var plans: [InboxRow] {
        guard let login = auth.viewer?.login, let index = harness.combined(org: org, configs.config(for: org).harnesses) else { return [] }
        return index.documents(.plans)
            .filter { $0.followsStandard && $0.owner?.lowercased() == login.lowercased() }
            .filter { !["done", "abandoned"].contains(($0.status ?? "").lowercased()) }
            .sorted { ($0.date ?? .distantPast) > ($1.date ?? .distantPast) }
            .map { plan in
                InboxRow(
                    id: "plan-\(plan.path)", title: plan.title, reference: "Plan",
                    people: [], checks: nil,
                    state: [plan.statusLabel, plan.tasks > 0 ? "\(plan.tasksDone) of \(plan.tasks) tasks" : nil].compactMap { $0 }.joined(separator: ", "),
                    stateColor: .secondary, tint: ChartPalette.violet, since: plan.date, sinceLabel: "Dated",
                    size: nil, page: .harnessDocument(plan.path)
                )
            }
    }

    private func issueRow(_ record: IssueRecord) -> InboxRow {
        InboxRow(
            id: "issue-\(record.id)", title: record.title, reference: Self.number(record.repo, record.number),
            people: [], checks: nil,
            state: record.isOpen ? (record.statusChanges.last?.status ?? "Open") : "Closed",
            stateColor: .secondary, tint: record.isOpen ? .green : .purple,
            since: record.closedAt ?? record.createdAt, sinceLabel: record.isOpen ? "Opened" : "Closed",
            size: nil, page: .issueReference(IssueReference(org: org, record: record))
        )
    }

    /// A note for each of `prs` that is stacked with another of them, by PR
    /// ID: the ones it merges after and the ones that merge after it. It is
    /// read from each PR's branches and description in the detail store, so
    /// a PR whose detail hasn't loaded yet has none, and a PR from a fork is
    /// read like any other (the detail doesn't say it is one).
    private func stackNotes(_ prs: [PullRequest]) -> [String: String] {
        var seen: Set<String> = []
        var items: [PullRequestDependencies.Item] = []
        var ids: [PRKey: String] = [:]
        for pr in prs where seen.insert(pr.id).inserted {
            guard let detail = details.detail(for: pr.id) else { continue }
            let key = PRKey(repo: pr.repo, number: pr.number)
            ids[key] = pr.id
            items.append(.init(
                key: key, headRef: detail.headRef, baseRef: detail.baseRef,
                written: PullRequestDependencies.written(in: detail.body, repo: pr.repo), state: pr.state
            ))
        }
        let notes = PullRequestDependencies.stackNotes(items)
        return Dictionary(notes.compactMap { key, note in ids[key].map { ($0, note) } }, uniquingKeysWith: { first, _ in first })
    }

    /// Fresher from the detail store when it has them.
    private func checks(_ pr: PullRequest) -> ItemDetail.CheckState? {
        details.detail(for: pr.id)?.checks ?? pr.checks
    }

    /// What's happened since your review: new commits, a reply, or both.
    private func changedState(_ pr: PullRequest, login: String) -> String {
        let reviewedAt = pr.reviewedAt?[login] ?? .distantPast
        let newCommits = (pr.lastCommitAt ?? .distantPast) > reviewedAt
        let replied = (pr.authorRepliedAt ?? .distantPast) > reviewedAt
        switch (newCommits, replied) {
        case (true, true): return "New commits and replies"
        case (true, false): return "New commits"
        case (false, true): return "Replied"
        case (false, false): return "Changed"
        }
    }

    static func number(_ repo: String, _ number: Int) -> String {
        "\(repo.split(separator: "/").last.map(String.init) ?? repo)#\(String(number))"
    }
}

/// One row of the Inbox table: a session, a PR or an issue.
struct InboxRow: Identifiable {
    let id: String
    let title: String
    let reference: String
    let people: [Person]
    let checks: ItemDetail.CheckState?
    let state: String
    let stateColor: Color
    let tint: Color
    let since: Date?
    let sinceLabel: String
    let size: (added: Int, removed: Int)?
    let page: DetailSelection?
    var session: UUID? = nil
    /// Set on a PR row, so Who marks who's been asked and who's reviewed.
    var reviewersOf: PullRequest? = nil
    /// The review to finish from the row's menu: set once its PR has merged.
    var finishableReview: UUID? = nil
    /// The review to put away from the row's menu: set on a held approval.
    var dismissableApproval: UUID? = nil
    var flags: [IssueSignals.Flag] = []
    /// Set on a PR row stacked with another in the Inbox: which it merges
    /// after and which merge after it (`PullRequestDependencies.stackNotes`).
    var stack: String? = nil

    /// The repo, from the reference: "api" from "api#3129", the
    /// last part of "acme/harness", or "Plan".
    var repoName: String {
        let repo = reference.split(separator: "#", maxSplits: 1).first.map(String.init) ?? reference
        return repo.split(separator: "/").last.map(String.init) ?? repo
    }

    var number: Int? {
        let parts = reference.split(separator: "#", maxSplits: 1)
        return parts.count == 2 ? Int(parts[1]) : nil
    }

    // What the columns sort by.
    var numberSort: Int { number ?? -1 }
    var whoSort: String { people.first?.displayName.lowercased() ?? "" }
    var sinceSort: Date { since ?? .distantPast }
    var sizeSort: Int { size.map { $0.added + $0.removed } ?? -1 }
    /// Failing first, then running, then passing, then none.
    var checksSort: Int {
        switch checks {
        case .failure, .error: 0
        case .pending, .expected: 1
        case .success: 2
        case nil: 3
        }
    }
}

/// When the row last moved, relative, with the full date on hover.
private struct SinceCell: View {
    let row: InboxRow

    var body: some View {
        if let since = row.since {
            let full = since.formatted(date: .abbreviated, time: .shortened)
            Text(since, format: .relative(presentation: .named))
                .foregroundStyle(.secondary)
                .help("\(row.sinceLabel) \(full)")
        }
    }
}

/// A PR's checks as an icon and a word, in the palette's status colours.
struct ChecksBadge: View {
    let state: ItemDetail.CheckState

    var body: some View {
        let (icon, color, text): (String, Color, String) = switch state {
        case .success: ("checkmark.circle.fill", ChartPalette.good, "Passing")
        case .failure, .error: ("xmark.circle.fill", ChartPalette.critical, "Failing")
        case .pending, .expected: ("clock.fill", ChartPalette.warning, "Running")
        }
        Label(text, systemImage: icon)
            .foregroundStyle(color)
            .labelStyle(.titleAndIcon)
    }
}

/// The signed-in person's share of the workload.
struct Inbox {
    struct Review {
        let pr: PullRequest
        let askedAt: Date?
    }

    struct AssignedIssue {
        let record: IssueRecord
        let signals: IssueSignals
        let inProgress: Bool

        /// Its board status and how long it's had it ("In progress, 3d").
        var status: String {
            let status = signals.status ?? (record.isOpen ? "Open" : "Closed")
            return signals.timeInStatus.map { "\(status), \($0.compactDuration)" } ?? status
        }

        var movedAt: Date { record.statusChanges.last?.at ?? record.createdAt }
    }

    let reviews: [Review]
    /// PRs you asked changes of that have had new commits or a reply since,
    /// with no pending review request of your own.
    let changed: [Review]
    let pullRequests: [PullRequest]
    let issues: [AssignedIssue]

    /// `isFinished` says whether a review request (PR node ID, when you were
    /// asked) was answered by a review you finished, which leaves `reviews`
    /// and so `count`, so the list and the badge agree.
    init(login: String, workload: Workload, history: IssueHistory?, workflow: IssueWorkflow, isFinished: (String, Date?) -> Bool = { _, _ in false }) {
        let open = workload.openPullRequests
        reviews = open
            .filter { $0.requestedReviewers.contains { $0.login == login } }
            .map { Review(pr: $0, askedAt: $0.reviewRequestedAt[login]) }
            .filter { !isFinished($0.pr.id, $0.askedAt) }
            .sorted { ($0.askedAt ?? $0.pr.createdAt) < ($1.askedAt ?? $1.pr.createdAt) }
        changed = open
            .filter { $0.author?.login != login && !$0.requestedReviewers.contains { $0.login == login } }
            .compactMap { pr in Self.changedSince(pr, login: login).map { Review(pr: pr, askedAt: $0) } }
            .sorted { ($0.askedAt ?? .distantPast) < ($1.askedAt ?? .distantPast) }
        pullRequests = Self.yourPullRequests(open, login: login)
        issues = Self.yourIssues(history, login: login, workflow: workflow)
    }

    /// The open issues assigned to you in `history`, as Your issues lists
    /// them: in progress first, then longest in their status. Gannin Remote
    /// lists them from here too.
    static func yourIssues(_ history: IssueHistory?, login: String, workflow: IssueWorkflow) -> [AssignedIssue] {
        let context = FieldContext(board: workflow.projectNumber, workflow: workflow, history: history)
        return (history.map { Array($0.issues.values) } ?? [])
            .filter { $0.isOpen && $0.assignees.contains(login) }
            .map { record in
                let signals = context.signals(record)
                return AssignedIssue(record: record, signals: signals, inProgress: signals.status.map(workflow.isInProgress) ?? false)
            }
            .sorted { a, b in
                a.inProgress != b.inProgress ? a.inProgress : (a.signals.timeInStatus ?? 0) > (b.signals.timeInStatus ?? 0)
            }
    }

    /// When you last asked for changes, has had new commits or a reply,
    /// else nil: the latest of the two, or nil if nothing's happened since.
    private static func changedSince(_ pr: PullRequest, login: String) -> Date? {
        guard pr.reviewStates?[login] == PullRequest.ReviewState.changesRequested.rawValue else { return nil }
        guard let reviewedAt = pr.reviewedAt?[login] else { return nil }
        return [pr.lastCommitAt, pr.authorRepliedAt].compactMap { $0 }.filter { $0 > reviewedAt }.max()
    }

    /// Your PRs among `open`, as Your pull requests lists them: what needs
    /// you first (changes asked for, failing checks), then the rest by how
    /// long since anything happened. Gannin Remote lists them from here too.
    static func yourPullRequests(_ open: [PullRequest], login: String) -> [PullRequest] {
        open
            .filter { $0.workers.contains(login) }
            .sorted { a, b in
                let (x, y) = (urgency(a), urgency(b))
                return x != y ? x < y : a.updatedAt < b.updatedAt
            }
    }

    private static func urgency(_ pr: PullRequest) -> Int {
        if pr.review == .changesRequested { return 0 }
        if pr.checks == .failure || pr.checks == .error { return 1 }
        return 2
    }

    /// Reviews waiting on you, and your PRs with changes asked for.
    var count: Int {
        reviews.count + pullRequests.filter { $0.review == .changesRequested }.count
    }

    /// What others have already done on a PR you're asked to review, in a
    /// phrase like "approved by Sam, commented by Ana"; empty if nobody has.
    /// Leaves out you, the author and automation accounts.
    static func otherReviews(_ pr: PullRequest, excluding login: String?) -> String {
        let verbs = ["APPROVED": "approved", "CHANGES_REQUESTED": "changes requested", "COMMENTED": "commented"]
        let names = Dictionary(pr.reviewers.map { ($0.login, $0.displayName) }, uniquingKeysWith: { first, _ in first })
        let others = pr.humanReviewStates.filter { reviewer in
            ![login, pr.author?.login].contains { $0?.caseInsensitiveCompare(reviewer.key) == .orderedSame }
        }
        return verbs.keys.sorted().compactMap { state in
            let who = others.filter { $0.value == state }.keys.sorted().map { names[$0] ?? $0 }
            return who.isEmpty ? nil : "\(verbs[state]!) by \(who.joined(separator: " and "))"
        }.joined(separator: ", ")
    }

    /// How a standing is tinted. Named rather than a `Color`, so Gannin
    /// Remote can send it to the phone.
    enum Tone {
        case quiet, warning, critical, good, info

        var color: Color {
            switch self {
            case .quiet: .secondary
            case .warning: .orange
            case .critical: ChartPalette.critical
            case .good: ChartPalette.good
            case .info: ChartPalette.blue
            }
        }
    }

    /// Where a PR of yours stands, in words and a tone.
    static func standing(_ pr: PullRequest, needsReview: Bool = true) -> (text: String, tone: Tone) {
        if pr.isDraft { return ("Draft", .quiet) }
        switch pr.review {
        case .changesRequested: return ("Changes requested", .critical)
        case .approved: return ("Approved", .good)
        default:
            if Workload.isStale(pr) { return ("Stale", .warning) }
            if pr.hasBeenReviewed { return ("Commented", .info) }
            let waiting = pr.requestedReviewers.map(\.displayName) + (pr.requestedTeams ?? []).map { "@\($0)" }
            if waiting.isEmpty, !needsReview { return ("No review needed", .quiet) }
            return (waiting.isEmpty ? "No reviewer" : "Waiting on \(waiting.joined(separator: ", "))", waiting.isEmpty ? .warning : .info)
        }
    }
}
