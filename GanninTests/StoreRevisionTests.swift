import Foundation
import Testing
@testable import Gannin

/// `WindowModel` rebuilds when a store's `revision` moves, so every change to
/// what the stores hold, in place or wholesale, has to move it.
struct StoreRevisionTests {
    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func uniqueFolder() -> String { "StoreRevisionTests-\(UUID().uuidString)" }

    private func person(_ login: String) -> Person { Person(login: login, name: nil, avatarUrl: nil) }

    private func pr(_ id: String) -> PullRequest {
        PullRequest(
            id: id, number: 7, title: "Title \(id)", url: URL(string: "https://github.com/acme/api/pull/7")!, repo: "acme/api",
            author: person("sam"), isDraft: false, state: "OPEN", createdAt: at(0), updatedAt: at(10), mergedAt: nil,
            reviewDecision: nil, additions: 12, deletions: 3, changedFiles: 4,
            assignees: [], requestedReviewers: [], reviewRequestedAt: [:], reviewers: [], linkedIssues: [],
            checks: nil, reviewStates: [:], reviewedAt: [:], lastCommitAt: nil, authorRepliedAt: nil
        )
    }

    private func issue(_ id: String) -> Gannin.Issue {
        Gannin.Issue(
            id: id, number: 3, title: "Issue \(id)", url: URL(string: "https://github.com/acme/api/issues/3")!, repo: "acme/api",
            author: person("sam"), state: "OPEN", createdAt: at(0), updatedAt: at(10), closedAt: nil,
            assignees: [], labels: [], linkedPullRequests: []
        )
    }

    private func snapshot() -> OrgSnapshot {
        OrgSnapshot(
            orgLogin: "acme", fetchedAt: at(30), peopleFetchedAt: nil, fullFetchedAt: at(0), lookbackDays: 14, members: [], teams: [],
            openPullRequests: [pr("a")], mergedPullRequests: [], issues: [issue("i")], unreadableRepos: nil, outsideReposFetched: nil, warnings: []
        )
    }

    @Test func theOrgStoresRevisionMovesWheneverItsSnapshotsChange() async throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: uniqueFolder(), directoryHint: .isDirectory)
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        let issues = SharedIssueStore(folder: uniqueFolder())
        defer { try? FileManager.default.removeItem(at: directory); pullRequests.clear(); issues.clear() }
        let cache = OrgSnapshotCache(directory: directory, pullRequests: pullRequests, issues: issues)
        await cache.save(snapshot())
        let store = OrgStore(auth: AuthStore(), activity: SyncActivity(), database: UserDatabase(), cache: cache)

        var revision = store.revision(for: "acme")
        store.loadCached("acme")
        #expect(store.snapshot(for: "acme") != nil)
        #expect(store.revision(for: "acme") != revision, "loading a snapshot")

        revision = store.revision(for: "acme")
        store.updatePullRequest("a", org: "acme") { $0.requestedReviewers = [person("lee")] }
        #expect(store.snapshot(for: "acme")?.openPullRequests.first?.requestedReviewers.map(\.login) == ["lee"])
        #expect(store.revision(for: "acme") != revision, "editing a PR in place")

        revision = store.revision(for: "acme")
        store.recordAssignees("i", org: "acme", assignees: [person("kim")])
        #expect(store.snapshot(for: "acme")?.issues.first?.assignees.map(\.login) == ["kim"])
        #expect(store.revision(for: "acme") != revision, "editing an issue's assignees in place")

        revision = store.revision(for: "acme")
        store.clearSnapshots()
        #expect(store.revision(for: "acme") != revision, "clearing the snapshots")
    }

    @Test func theMetricsStoresRevisionMovesWheneverItsHistoriesChange() throws {
        let cache = OrgJSONCache(folder: uniqueFolder())
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        defer { cache.clear(); pullRequests.clear() }
        let history = MetricsHistory(
            formatVersion: MetricsHistory.currentFormat, orgLogin: "acme", coveredFrom: at(0), syncedAt: at(30), openedPerWeek: [:]
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        try FileManager.default.createDirectory(at: cache.directory, withIntermediateDirectories: true)
        try encoder.encode(history).write(to: cache.directory.appending(path: "acme.json"))
        let store = MetricsStore(auth: AuthStore(), activity: SyncActivity(), pullRequestStore: pullRequests, cache: cache)

        var revision = store.revision
        store.loadCached("acme")
        #expect(store.history(for: "acme") != nil)
        #expect(store.revision != revision, "loading a history")

        revision = store.revision
        store.clear()
        #expect(store.history(for: "acme") == nil)
        #expect(store.revision != revision, "clearing the histories")
    }
}
