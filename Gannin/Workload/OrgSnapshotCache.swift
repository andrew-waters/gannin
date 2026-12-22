import Foundation

/// An org's snapshot on disk: its own file, which lists the PRs' IDs, with
/// the PRs themselves in `PullRequestStore`.
struct OrgSnapshotCache {
    static let defaultDirectory = AppPaths.support.appending(path: "Snapshots", directoryHint: .isDirectory)
    /// The app's own, whose file writes `QuitGuard` waits for.
    static let shared = OrgSnapshotCache()

    let directory: URL
    let pullRequests: PullRequestStore
    let issues: SharedIssueStore
    /// Writes the snapshot file away from the main actor, one file per org.
    private let writer: AsyncFileWriter

    init(directory: URL = Self.defaultDirectory, pullRequests: PullRequestStore = .shared, issues: SharedIssueStore = .shared) {
        self.directory = directory
        self.pullRequests = pullRequests
        self.issues = issues
        writer = AsyncFileWriter(directory: directory, fileURL: { directory.appending(path: "\($0).json") })
    }

    /// Blocks until the snapshot file writes handed over so far are done; at
    /// quit, where nothing can await.
    func flush() {
        writer.flush()
    }

    /// Reads the PR and issue stores' files for `login` away from the main
    /// actor, so `load` finds them held instead of decoding them there.
    func prepare(_ login: String) async {
        await pullRequests.prepare(login)
        await issues.prepare(login)
    }

    /// The saved snapshot with its PRs, or nil when there's none or the store
    /// no longer holds the PRs it lists, which a refresh then fetches again.
    /// A snapshot from before PRs or open issues moved to their stores brings
    /// them along.
    func load(_ login: String) -> OrgSnapshot? {
        guard let data = try? Data(contentsOf: fileURL(login)),
              var snapshot = try? Self.decoder.decode(OrgSnapshot.self, from: data) else {
            return nil
        }
        var migrated = false
        if let legacy = try? Self.decoder.decode(OrgSnapshot.Legacy.self, from: data) {
            pullRequests.merge((legacy.openPullRequests + legacy.mergedPullRequests).map { StoredPullRequest(workload: $0) }, org: login)
            snapshot.storedOpenIDs = legacy.openPullRequests.map(\.id)
            snapshot.storedMergedIDs = legacy.mergedPullRequests.map(\.id)
            migrated = true
        }
        if let legacy = try? Self.decoder.decode(OrgSnapshot.LegacyIssues.self, from: data) {
            issues.merge(legacy.issues.map { StoredIssue(workload: $0) }, org: login)
            snapshot.storedIssueIDs = legacy.issues.map(\.id)
            migrated = true
        }
        guard let hydrated = hydrated(snapshot, org: login) else { return nil }
        if migrated { write(hydrated) }
        return hydrated
    }

    /// Writes the snapshot, its PRs going to the store first: a file listing
    /// PRs the store doesn't have would be dropped on the next load. PRs and
    /// issues that have left the snapshot lose the workload's part of the
    /// store.
    ///
    /// Building the stored values, comparing them with what's held and
    /// encoding the file run off the main actor; only installing the result
    /// in the stores runs on it. Returns once the file is written.
    ///
    /// A store whose workload part was cleared meanwhile installs nothing, so
    /// the clear isn't undone, and the snapshot file isn't written. The other
    /// store still installs its change when only one was cleared, so the
    /// stores can then disagree until the next refresh saves again.
    func save(_ snapshot: OrgSnapshot) async {
        let org = snapshot.orgLogin
        let work = await prepareSave(snapshot)
        // The stores go first, so the file never lists PRs they lack.
        let pullRequestsApplied = pullRequests.apply(work.pullRequests, org: org, epoch: work.pullRequestEpoch)
        let issuesApplied = issues.apply(work.issues, org: org, epoch: work.issueEpoch)
        guard pullRequestsApplied, issuesApplied, let data = work.file else { return }
        writer.save(org) { data }
        await writer.settle()
    }

    private struct PreparedSave: Sendable {
        let pullRequests: PullRequestWorkloadDelta
        let pullRequestEpoch: Int
        let issues: IssueWorkloadDelta
        let issueEpoch: Int
        let file: Data?
    }

    /// Works out what `save` changes, away from the main actor. The held
    /// dictionaries are captured in here and gone when it returns, so the
    /// stores' first write after it doesn't copy them.
    private func prepareSave(_ snapshot: OrgSnapshot) async -> PreparedSave {
        let org = snapshot.orgLogin
        let (heldPullRequests, pullRequestEpoch) = pullRequests.capture(org: org)
        let (heldIssues, issueEpoch) = issues.capture(org: org)
        return await Task.detached {
            let all = snapshot.openPullRequests + snapshot.mergedPullRequests
            return PreparedSave(
                pullRequests: .make(base: heldPullRequests, incoming: all.map { StoredPullRequest(workload: $0) }, onlyChangedWorkload: false),
                pullRequestEpoch: pullRequestEpoch,
                issues: .make(base: heldIssues, incoming: snapshot.issues.map { StoredIssue(workload: $0) }, onlyChangedWorkload: true),
                issueEpoch: issueEpoch,
                file: Self.encoded(snapshot)
            )
        }.value
    }

    #if DEMO
    /// Saves a snapshot on the calling thread, for the demo's seeding at
    /// launch, which has nothing to await and nothing yet reading the stores.
    func seed(_ snapshot: OrgSnapshot) {
        let all = snapshot.openPullRequests + snapshot.mergedPullRequests
        pullRequests.merge(all.map { StoredPullRequest(workload: $0) }, org: snapshot.orgLogin)
        issues.merge(snapshot.issues.map { StoredIssue(workload: $0) }, org: snapshot.orgLogin)
        write(snapshot)
    }
    #endif

    /// A change to a PR made after a write to GitHub, saved once a burst of
    /// them ends.
    func update(_ pr: PullRequest, org: String) {
        pullRequests.merge([StoredPullRequest(workload: pr)], org: org, delayed: true)
    }

    func clear() {
        writer.reset()
        try? FileManager.default.removeItem(at: directory)
        pullRequests.clear(.workload)
        issues.clear(.workload)
    }

    private func hydrated(_ snapshot: OrgSnapshot, org: String) -> OrgSnapshot? {
        guard let openIDs = snapshot.storedOpenIDs, let mergedIDs = snapshot.storedMergedIDs,
              let issueIDs = snapshot.storedIssueIDs else { return nil }
        let held = pullRequests.pullRequests(org: org)
        let heldIssues = issues.issues(org: org)
        let open = openIDs.compactMap { held[$0]?.workloadPullRequest }
        let merged = mergedIDs.compactMap { held[$0]?.workloadPullRequest }
        guard open.count == openIDs.count, merged.count == mergedIDs.count else { return nil }
        // An issue the history has since seen closed is left out, not missing.
        var openIssues: [Issue] = []
        for id in issueIDs {
            guard let stored = heldIssues[id], stored.workload != nil else { return nil }
            if let issue = stored.workloadIssue { openIssues.append(issue) }
        }
        var snapshot = snapshot
        snapshot.openPullRequests = open
        snapshot.mergedPullRequests = merged
        snapshot.issues = openIssues
        return snapshot
    }

    /// Writes on the calling thread, for the one-off migration in `load`.
    private func write(_ snapshot: OrgSnapshot) {
        guard let data = Self.encoded(snapshot) else { return }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try? data.write(to: fileURL(snapshot.orgLogin), options: .atomic)
    }

    /// The snapshot's file: its PRs and issues as a list of IDs in order, the
    /// values themselves being in the stores. Makes its own encoder because
    /// encoders aren't shared between threads.
    private nonisolated static func encoded(_ snapshot: OrgSnapshot) -> Data? {
        var saved = snapshot
        saved.storedOpenIDs = snapshot.openPullRequests.map(\.id)
        saved.storedMergedIDs = snapshot.mergedPullRequests.map(\.id)
        saved.storedIssueIDs = snapshot.issues.map(\.id)
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return try? encoder.encode(saved)
    }

    private func fileURL(_ login: String) -> URL {
        directory.appending(path: "\(login).json")
    }

    private static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }()
}
