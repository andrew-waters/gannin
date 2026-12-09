import Foundation
import Testing
@testable import Gannin

/// What happens to the stores while `OrgSnapshotCache.save` works out its
/// change away from the main actor: the change is worked out against what
/// `capture` returned, and `apply` installs it later.
struct OrgSnapshotSaveTests {
    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func person(_ login: String) -> Person { Person(login: login, name: nil, avatarUrl: nil) }

    private func pr(_ id: String, checks: ItemDetail.CheckState? = .pending, updated: Double = 10) -> PullRequest {
        PullRequest(
            id: id, number: 7, title: "Title \(id)", url: URL(string: "https://github.com/acme/api/pull/7")!, repo: "acme/api",
            author: person("sam"), isDraft: false, state: "OPEN", createdAt: at(0), updatedAt: at(updated), mergedAt: nil,
            reviewDecision: nil, additions: 12, deletions: 3, changedFiles: 4, assignees: [], requestedReviewers: [],
            reviewRequestedAt: [:], reviewers: [], linkedIssues: [], checks: checks, reviewStates: nil, reviewedAt: nil,
            lastCommitAt: nil, authorRepliedAt: nil
        )
    }

    private func snapshot(_ pullRequests: [PullRequest]) -> OrgSnapshot {
        OrgSnapshot(
            orgLogin: "acme", fetchedAt: at(30), peopleFetchedAt: nil, fullFetchedAt: at(0), lookbackDays: 14, members: [], teams: [],
            openPullRequests: pullRequests, mergedPullRequests: [], issues: [], unreadableRepos: nil, outsideReposFetched: nil, warnings: []
        )
    }

    private func stored(_ pullRequests: [PullRequest]) -> [StoredPullRequest] {
        pullRequests.map { StoredPullRequest(workload: $0) }
    }

    private func json(_ url: URL) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any]) ?? [:]
    }

    /// Stores of this test's own, holding PRs `a` and `b` as fetched at `updatedAt` 10.
    private func seeded() async -> (store: PullRequestStore, cache: OrgSnapshotCache, directory: URL) {
        let directory = FileManager.default.temporaryDirectory.appending(path: "OrgSnapshotSaveTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let store = PullRequestStore(folder: "OrgSnapshotSaveTests-\(UUID().uuidString)")
        let cache = OrgSnapshotCache(directory: directory, pullRequests: store, issues: SharedIssueStore(folder: "OrgSnapshotSaveTests-issues-\(UUID().uuidString)"))
        await cache.save(snapshot([pr("a"), pr("b")]))
        return (store, cache, directory)
    }

    @Test func anEditMadeWhileTheChangeIsWorkedOutSurvivesWhileAnUneditedPRTakesTheFetch() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        // A refetch of both at the same `updatedAt`, with their checks changed.
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b", checks: .success)]))
        // The edit lands after the fetch was captured and before it's applied.
        store.update("a", org: "acme") { $0.workload?.requestedReviewers = [person("lee")] }
        #expect(store.apply(delta, org: "acme", epoch: epoch))

        let held2 = store.pullRequests(org: "acme")
        #expect(held2["a"]?.workloadPullRequest?.requestedReviewers.map(\.login) == ["lee"])
        #expect(held2["b"]?.workloadPullRequest?.checks == .success)
    }

    @Test func aMergeByAnotherStoreWhileTheChangeIsWorkedOutIsKept() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b")]))
        var withMetrics = store.pullRequests(org: "acme")["a"]!
        withMetrics.metrics = MetricsExtras(updatedAt: nil, firstCommitAt: nil, readyAt: nil, reviews: [], reviewRequests: [])
        store.merge([withMetrics], org: "acme")
        store.apply(delta, org: "acme", epoch: epoch)

        let result = store.pullRequests(org: "acme")["a"]
        #expect(result?.metrics != nil)
        #expect(result?.workloadPullRequest?.checks == .success)
    }

    @Test func aPullRequestLeavingTheSnapshotWhileOthersMergeLosesOnlyTheWorkloadsPart() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("b")]))
        var withWorkLog = store.pullRequests(org: "acme")["a"]!
        withWorkLog.workLog = WorkLogExtras(updatedAt: nil, closedAt: nil, mergedBy: nil, commits: [], reviews: [], isDraft: nil, closingIssues: [])
        store.merge([withWorkLog], org: "acme")
        store.apply(delta, org: "acme", epoch: epoch)

        let result = store.pullRequests(org: "acme")["a"]
        #expect(result?.workload == nil)
        #expect(result?.workLog != nil)
    }

    @Test func aClearWhileTheChangeIsWorkedOutIsNotUndone() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b", checks: .success), pr("c")]))
        store.clear()
        #expect(store.apply(delta, org: "acme", epoch: epoch) == false)
        #expect(store.pullRequests(org: "acme").isEmpty)
    }

    @Test func clearingTheWorkloadsPartWhileTheChangeIsWorkedOutIsNotUndone() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }

        let (held, epoch) = store.capture(org: "acme")
        let delta = PullRequestWorkloadDelta.make(base: held, incoming: stored([pr("a", checks: .success), pr("b")]))
        store.clear(.workload)
        #expect(store.apply(delta, org: "acme", epoch: epoch) == false)
        #expect(store.pullRequests(org: "acme").isEmpty)
    }

    @Test func theSnapshotFileIsWrittenOnlyOnceTheStoreHoldsThePullRequestsItLists() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }
        cache.clear()
        #expect(!FileManager.default.fileExists(atPath: directory.appending(path: "acme.json").path))

        await cache.save(snapshot([pr("a"), pr("b")]))
        let listed = json(directory.appending(path: "acme.json"))["storedOpenIDs"] as? [String] ?? []
        #expect(listed == ["a", "b"])
        #expect(listed.allSatisfy { store.pullRequests(org: "acme")[$0]?.workload != nil })
    }

    @Test func aSnapshotSavedAfterAClearIsNotLostToTheClearsFolderRemoval() async {
        let (store, cache, directory) = await seeded()
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); cache.issues.clear() }
        cache.clear()
        await cache.save(snapshot([pr("a")]))
        // Let the writer's queued folder removal run, then read the file again.
        cache.flush()
        #expect(cache.load("acme")?.openPullRequests.map(\.id) == ["a"])
    }

    /// The time the main actor spends on a refresh of a large org that
    /// changed nothing, as the save used to spend it and as it does now.
    @Test func theMainActorsShareOfASaveOfALargeOrgIsMuchSmallerThanItWas() async {
        let directory = FileManager.default.temporaryDirectory.appending(path: "OrgSnapshotSaveTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let store = PullRequestStore(folder: "OrgSnapshotSaveTests-\(UUID().uuidString)")
        let issues = SharedIssueStore(folder: "OrgSnapshotSaveTests-issues-\(UUID().uuidString)")
        let cache = OrgSnapshotCache(directory: directory, pullRequests: store, issues: issues)
        defer { try? FileManager.default.removeItem(at: directory); store.clear(); issues.clear() }
        let all = (0..<5000).map { pr("p\($0)") }
        let big = snapshot(all)
        await cache.save(big)

        // What `save` did on the main actor before: build, merge and prune.
        let clock = ContinuousClock()
        let before = clock.measure {
            store.merge(stored(all), org: "acme")
            store.prune(.workload, org: "acme", keeping: Set(all.map(\.id)))
        }
        // What it does now: capture before the work, apply after it.
        let (held, epoch) = store.capture(org: "acme")
        let delta = await Task.detached { PullRequestWorkloadDelta.make(base: held, incoming: all.map { StoredPullRequest(workload: $0) }) }.value
        let after = clock.measure {
            _ = store.capture(org: "acme")
            store.apply(delta, org: "acme", epoch: epoch)
        }
        print("save main-actor time, 5000 unchanged PRs: before \(before), after \(after)")
        #expect(after < before)
    }
}
