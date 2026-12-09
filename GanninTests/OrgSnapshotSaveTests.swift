import Foundation
import Testing
@testable import Gannin

/// What happens to the stores while `OrgSnapshotCache.save` works out its
/// change away from the main actor: the change is worked out against what
/// `capture` returned, and `apply` installs it later.
struct OrgSnapshotSaveTests {
    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func person(_ login: String) -> Person { Person(login: login, name: nil, avatarUrl: nil) }

    private func pr(_ id: String, title: String? = nil, checks: ItemDetail.CheckState? = .pending, updated: Double = 10) -> PullRequest {
        PullRequest(
            id: id, number: 7, title: title ?? "Title \(id)", url: URL(string: "https://github.com/acme/api/pull/7")!, repo: "acme/api",
            author: person("sam"), isDraft: false, state: "OPEN", createdAt: at(0), updatedAt: at(updated), mergedAt: nil,
            reviewDecision: nil, additions: 12, deletions: 3, changedFiles: 4, assignees: [], requestedReviewers: [],
            reviewRequestedAt: [:], reviewers: [], linkedIssues: [], checks: checks, reviewStates: nil, reviewedAt: nil,
            lastCommitAt: nil, authorRepliedAt: nil
        )
    }

    private func issue(_ id: String, updated: Double = 10, linked: Bool = true) -> Gannin.Issue {
        Gannin.Issue(
            id: id, number: 3, title: "Issue \(id)", url: URL(string: "https://github.com/acme/api/issues/3")!, repo: "acme/api",
            author: person("sam"), state: "OPEN", createdAt: at(0), updatedAt: at(updated), closedAt: nil,
            assignees: [person("kim")], labels: [IssueLabel(name: "bug", color: "d73a4a")],
            linkedPullRequests: linked
                ? [LinkedItem(id: "p1", number: 7, title: "PR", url: URL(string: "https://github.com/acme/api/pull/7")!, repo: "acme/api", state: "OPEN")]
                : []
        )
    }

    private func snapshot(_ pullRequests: [PullRequest], issues: [Gannin.Issue] = []) -> OrgSnapshot {
        OrgSnapshot(
            orgLogin: "acme", fetchedAt: at(30), peopleFetchedAt: nil, fullFetchedAt: at(0), lookbackDays: 14, members: [], teams: [],
            openPullRequests: pullRequests, mergedPullRequests: [], issues: issues, unreadableRepos: nil, outsideReposFetched: nil, warnings: []
        )
    }

    private func stored(_ pullRequests: [PullRequest]) -> [StoredPullRequest] {
        pullRequests.map { StoredPullRequest(workload: $0) }
    }

    private func json(_ url: URL) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any]) ?? [:]
    }

    private func fileExists(_ directory: URL) -> Bool {
        FileManager.default.fileExists(atPath: directory.appending(path: "acme.json").path)
    }

    /// Stores of this test's own, holding PRs `a` and `b` and issue `a`, as
    /// fetched at `updatedAt` 10.
    private func seeded() async -> (store: PullRequestStore, issues: SharedIssueStore, cache: OrgSnapshotCache, directory: URL) {
        let directory = FileManager.default.temporaryDirectory.appending(path: "OrgSnapshotSaveTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let store = PullRequestStore(folder: "OrgSnapshotSaveTests-\(UUID().uuidString)")
        let issues = SharedIssueStore(folder: "OrgSnapshotSaveTests-issues-\(UUID().uuidString)")
        let cache = OrgSnapshotCache(directory: directory, pullRequests: store, issues: issues)
        await cache.save(snapshot([pr("a"), pr("b")], issues: [issue("a")]))
        return (store, issues, cache, directory)
    }

    // MARK: Pull requests, a delta applied by hand

    @Test func anEditMadeWhileTheChangeIsWorkedOutSurvivesWhileAnUneditedPRTakesTheFetch() async {
        let (store, issues, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        // A refetch of both at the same `updatedAt`, with their checks changed.
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b", checks: .success)]), onlyChangedWorkload: false)
        // The edit lands after the fetch was captured and before it's applied.
        store.update("a", org: "acme") { $0.workload?.requestedReviewers = [person("lee")] }
        #expect(store.apply(delta, org: "acme", epoch: epoch))

        let held2 = store.pullRequests(org: "acme")
        #expect(held2["a"]?.workloadPullRequest?.requestedReviewers.map(\.login) == ["lee"])
        #expect(held2["b"]?.workloadPullRequest?.checks == .success)
        _ = cache
    }

    @Test func aFetchNewerThanAnotherStoresMergeMeanwhileIsNotHeldBackByIt() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", title: "Newest", updated: 30)]), onlyChangedWorkload: false)
        // Another store's fetch of the same PR, newer than the held one and
        // older than this fetch, merges in before this one is applied.
        store.merge(stored([pr("a", title: "Middle", updated: 20)]), org: "acme")
        store.apply(delta, org: "acme", epoch: epoch)

        let result = store.pullRequests(org: "acme")["a"]
        #expect(result?.core.title == "Newest")
        #expect(result?.workload?.updatedAt == at(30))
    }

    @Test func aMergeByAnotherStoreWhileTheChangeIsWorkedOutIsKept() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b")]), onlyChangedWorkload: false)
        var withMetrics = store.pullRequests(org: "acme")["a"]!
        withMetrics.metrics = MetricsExtras(updatedAt: nil, firstCommitAt: nil, readyAt: nil, reviews: [], reviewRequests: [])
        store.merge([withMetrics], org: "acme")
        store.apply(delta, org: "acme", epoch: epoch)

        let result = store.pullRequests(org: "acme")["a"]
        #expect(result?.metrics != nil)
        #expect(result?.workloadPullRequest?.checks == .success)
    }

    @Test func aPullRequestLeavingTheSnapshotWhileOthersMergeLosesOnlyTheWorkloadsPart() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("b")]), onlyChangedWorkload: false)
        var withWorkLog = store.pullRequests(org: "acme")["a"]!
        withWorkLog.workLog = WorkLogExtras(updatedAt: nil, closedAt: nil, mergedBy: nil, commits: [], reviews: [], isDraft: nil, closingIssues: [])
        store.merge([withWorkLog], org: "acme")
        store.apply(delta, org: "acme", epoch: epoch)

        let result = store.pullRequests(org: "acme")["a"]
        #expect(result?.workload == nil)
        #expect(result?.workLog != nil)
    }

    @Test func aClearWhileTheChangeIsWorkedOutIsNotUndone() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b", checks: .success), pr("c")]), onlyChangedWorkload: false)
        store.clear()
        #expect(store.apply(delta, org: "acme", epoch: epoch) == false)
        #expect(store.pullRequests(org: "acme").isEmpty)
    }

    @Test func clearingTheWorkloadsPartWhileTheChangeIsWorkedOutIsNotUndone() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b")]), onlyChangedWorkload: false)
        store.clear(.workload)
        #expect(store.apply(delta, org: "acme", epoch: epoch) == false)
        #expect(store.pullRequests(org: "acme").isEmpty)
    }

    @Test func clearingAnotherStoresPartWhileTheChangeIsWorkedOutDoesNotDropIt() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b")]), onlyChangedWorkload: false)
        store.clear(.metrics)
        #expect(store.apply(delta, org: "acme", epoch: epoch))
        #expect(store.pullRequests(org: "acme")["a"]?.workloadPullRequest?.checks == .success)
    }

    // MARK: Issues, a delta applied by hand

    @Test func aLabelEditMadeWhileTheChangeIsWorkedOutSurvivesTheFetchAtTheSameUpdatedAt() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = issues.capture(org: "acme")
        // The workload part differs (no linked PRs now), so the fetch is merged.
        let delta = IssueWorkloadDelta.make(base: held, incoming: [StoredIssue(workload: issue("a", linked: false))], onlyChangedWorkload: true)
        issues.update("a", org: "acme") { $0.setLabels(["bug", "edited"]) }
        #expect(issues.apply(delta, org: "acme", epoch: epoch))

        let result = issues.issues(org: "acme")["a"]
        #expect(result?.core.labels.map(\.name) == ["bug", "edited"])
        #expect(result?.workload?.linkedPullRequests.isEmpty == true)
    }

    @Test func aFetchAtANewerUpdatedAtReplacesALabelEditMadeMeanwhile() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = issues.capture(org: "acme")
        let delta = IssueWorkloadDelta.make(base: held, incoming: [StoredIssue(workload: issue("a", updated: 20))], onlyChangedWorkload: true)
        issues.update("a", org: "acme") { $0.setLabels(["bug", "edited"]) }
        issues.apply(delta, org: "acme", epoch: epoch)

        #expect(issues.issues(org: "acme")["a"]?.core.labels.map(\.name) == ["bug"])
    }

    @Test func aHistoryMergedWhileTheChangeIsWorkedOutIsKept() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = issues.capture(org: "acme")
        let delta = IssueWorkloadDelta.make(base: held, incoming: [StoredIssue(workload: issue("a", linked: false))], onlyChangedWorkload: true)
        var withHistory = issues.issues(org: "acme")["a"]!
        withHistory.history = HistoryIssueExtras(
            updatedAt: at(10), issueType: nil, milestone: nil, parentID: nil, stateReason: nil, statusChanges: [], assignedAt: [],
            reopenedAt: [], subIssuesAddedAt: [], linkedPullRequests: [], mentionedInPullRequests: nil, projectFields: []
        )
        issues.merge([withHistory], org: "acme")
        issues.apply(delta, org: "acme", epoch: epoch)

        let result = issues.issues(org: "acme")["a"]
        #expect(result?.history != nil)
        #expect(result?.workload?.linkedPullRequests.isEmpty == true)
    }

    @Test func clearingTheIssuesWorkloadPartWhileTheChangeIsWorkedOutIsNotUndone() async {
        let (store, issues, _, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let (held, epoch) = issues.capture(org: "acme")
        let delta = IssueWorkloadDelta.make(base: held, incoming: [StoredIssue(workload: issue("a", linked: false))], onlyChangedWorkload: true)
        issues.clear(.workload)
        #expect(issues.apply(delta, org: "acme", epoch: epoch) == false)
        #expect(issues.issues(org: "acme").isEmpty)
    }

    // MARK: save itself

    @Test func anEditMadeWhileSaveIsWorkingSurvivesIt() async {
        let (store, issues, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let saving = Task { await cache.save(snapshot([pr("a", checks: .success), pr("b", checks: .success)])) }
        // Lets the save run to where it waits for its detached work.
        await Task.yield()
        store.update("a", org: "acme") { $0.workload?.requestedReviewers = [person("lee")] }
        await saving.value

        let held = store.pullRequests(org: "acme")
        #expect(held["a"]?.workloadPullRequest?.requestedReviewers.map(\.login) == ["lee"])
        #expect(held["b"]?.workloadPullRequest?.checks == .success)
        #expect(json(directory.appending(path: "acme.json"))["storedOpenIDs"] as? [String] == ["a", "b"])
    }

    @Test func aClearWhileSaveIsWorkingIsNotUndoneAndNoSnapshotFileIsWritten() async {
        let (store, issues, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }

        let saving = Task { await cache.save(snapshot([pr("a", checks: .success), pr("c")], issues: [issue("a", updated: 20)])) }
        await Task.yield()
        cache.clear()
        await saving.value
        cache.flush()

        #expect(store.pullRequests(org: "acme").isEmpty)
        #expect(issues.issues(org: "acme").isEmpty)
        #expect(!fileExists(directory))
    }

    @Test func theSnapshotFileIsWrittenOnlyOnceTheStoreHoldsThePullRequestsItLists() async {
        let (store, issues, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }
        cache.clear()
        #expect(!fileExists(directory))

        await cache.save(snapshot([pr("a"), pr("b")]))
        let listed = json(directory.appending(path: "acme.json"))["storedOpenIDs"] as? [String] ?? []
        #expect(listed == ["a", "b"])
        #expect(listed.allSatisfy { store.pullRequests(org: "acme")[$0]?.workload != nil })
    }

    @Test func aSnapshotSavedAfterAClearIsNotLostToTheClearsFolderRemoval() async {
        let (store, issues, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }
        cache.clear()
        await cache.save(snapshot([pr("a")]))
        // Lets the writer's queued folder removal run, then reads the file again.
        cache.flush()
        #expect(cache.load("acme")?.openPullRequests.map(\.id) == ["a"])
    }
}
