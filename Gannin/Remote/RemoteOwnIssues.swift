import Foundation
import GanninRemote

/// The open issues assigned to you, as the Inbox's Your issues lists them (`Inbox.yourIssues`), and
/// Work on This or Plan This started on one from the phone as the Mac's buttons start them. Only
/// orgs whose issue history is in memory are listed: one whose Inbox or Issues a window on this
/// Mac has shown since launch.
@MainActor
final class RemoteOwnIssues {
    private let orgs: OrgStore
    private let issues: IssueStore
    private let configs: OrgConfigStore
    private let sessions: SessionStore
    private let details: DetailStore
    private let harness: HarnessStore
    private let auth: AuthStore

    init(orgs: OrgStore, issues: IssueStore, configs: OrgConfigStore, sessions: SessionStore, details: DetailStore, harness: HarnessStore, auth: AuthStore) {
        self.orgs = orgs
        self.issues = issues
        self.configs = configs
        self.sessions = sessions
        self.details = details
        self.harness = harness
        self.auth = auth
    }

    /// Every org's list in the order of the org list, each in the Inbox's order, at most
    /// `RemoteOwnIssue.maxIssues` in all, and fewer when they don't fit one message.
    func list() -> [RemoteOwnIssue] {
        RemoteList.fitting(listed().map { org, item in remote(item, org: org) }) { .ownIssues(issues: $0) }
    }

    /// Starts Work on This or Plan This on an issue the phone was sent, or opens the session it
    /// already has. Its tab is added on the Mac without being shown, and its Claude Code started,
    /// as nothing on the Mac is opening it. Work on This takes the team's default prompts, the
    /// routed workflow and where the Mac would run it by default, and is recorded in its project
    /// when the person said so on the phone or the Mac records without asking.
    func start(_ issueID: String, as start: RemoteIssueStart, record: Bool) async -> RemoteStartResult {
        // Only an issue the Mac would list now: the phone names nothing else.
        guard let found = listed().first(where: { $0.item.record.id == issueID }) else { return .refused(reason: .notYourIssue) }
        let org = found.org
        let reference = IssueReference(org: org, record: found.item.record)
        switch start {
        case .work:
            if let existing = sessions.session(forIssue: reference.id) {
                // The phone doesn't list a finished session, so it would wait for one that never comes.
                guard existing.archivedAt == nil else { return .failed(message: "This issue's session is finished. Open it on the Mac.") }
                launch(existing.id)
                return .started(session: existing.id.uuidString)
            }
            guard let setup = WorkOnThisLauncher.harness(for: reference, configs: configs, issues: issues),
                  SessionStore.unavailable(org: org, harness: setup) == nil,
                  let session = WorkOnThisLauncher.makeSession(
                      for: reference, setup: setup, choice: nil, placement: WorkOnThisLauncher.placement(for: reference, configs: configs, issues: issues),
                      sessions: sessions, issues: issues, details: details, harness: harness, configs: configs
                  ) else { return .refused(reason: .noProject) }
            // Committed before the terminal starts, so its pull brings the brief.
            if record || SessionStore.recordsWithoutAsking(repo: setup.repo) {
                await sessions.record(session.id, startedBy: auth.viewer?.login)
            }
            launch(session.id)
            return .started(session: session.id.uuidString)
        case .plan:
            if let existing = sessions.planningSession(forIssue: reference.id) {
                launch(existing.id)
                return .started(session: existing.id.uuidString)
            }
            let config = configs.config(for: org)
            guard let place = planningHarness(for: reference) else { return .refused(reason: .noProject) }
            let session = sessions.startPlanning(
                org: org, topic: reference.title, documentPath: nil, issue: reference, harness: place.setup, harnessPath: place.path,
                guidance: HarnessAuthoring.guidance(for: .plans, config: config, org: org), filing: config.filing, reveals: false
            )
            launch(session.id)
            return .started(session: session.id.uuidString)
        }
    }

    // MARK: Listing

    private func listed() -> [(org: String, item: Inbox.AssignedIssue)] {
        guard let login = auth.viewer?.login else { return [] }
        var listed: [(org: String, item: Inbox.AssignedIssue)] = []
        for org in orgs.orgs.map(\.login) {
            guard let history = issues.history(for: org) else { continue }
            for item in Inbox.yourIssues(history, login: login, workflow: configs.config(for: org).workflow) {
                listed.append((org, item))
                if listed.count == RemoteOwnIssue.maxIssues { return listed }
            }
        }
        return listed
    }

    private func remote(_ item: Inbox.AssignedIssue, org: String) -> RemoteOwnIssue {
        let reference = IssueReference(org: org, record: item.record)
        let work = sessions.session(forIssue: reference.id).flatMap { $0.archivedAt == nil ? $0 : nil }
        let setup = WorkOnThisLauncher.harness(for: reference, configs: configs, issues: issues)
        // As the Mac's button decides. Not `harnessPath`, which can search the disk for a checkout
        // and is read here on every refresh: Work on This clones a harness that isn't on this Mac.
        let blocked = SessionStore.unavailable(org: org, harness: setup)
        return RemoteOwnIssue(
            id: reference.id, org: org, reference: reference.reference,
            title: String(reference.title.prefix(RemoteOwnIssue.maxText)), url: reference.url.absoluteString,
            status: String(item.status.prefix(RemoteOwnIssue.maxText)), inProgress: item.inProgress, movedAt: item.movedAt,
            workSession: work?.id.uuidString,
            planSession: sessions.planningSession(forIssue: reference.id)?.id.uuidString,
            cannotStart: blocked.map { String($0.prefix(RemoteOwnIssue.maxText)) },
            // Asked only before a new session: one already running was recorded, or not, when it started.
            asksToRecordIn: work == nil ? setup.flatMap { SessionStore.recordsWithoutAsking(repo: $0.repo) ? nil : $0.repo } : nil
        )
    }

    // MARK: Starting

    /// Where Plan This plans the issue: the project covering its own repository, as the Mac's
    /// button picks it.
    private func planningHarness(for reference: IssueReference) -> (setup: HarnessConfig, path: String)? {
        guard let setup = configs.config(for: reference.org).harness(covering: [reference.repo]),
              SessionStore.unavailable(org: reference.org, harness: setup) == nil,
              let path = SessionStore.harnessPath(org: reference.org, repo: setup.repo) else { return nil }
        return (setup, path)
    }

    private func launch(_ id: UUID) {
        guard let session = sessions.sessions[id] else { return }
        sessions.addTab(id, after: nil)
        _ = sessions.open(session)
    }
}
