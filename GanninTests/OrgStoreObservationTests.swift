import Foundation
import Testing
@testable import Gannin

/// What an edit to one PR invalidates: that PR's readers and its org's
/// whole-org readers, and nothing of another PR or another org.
struct OrgStoreObservationTests {
    /// Whether an observed read has been invalidated.
    nonisolated final class Probe: @unchecked Sendable {
        nonisolated(unsafe) var fired = false
    }

    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func uniqueFolder() -> String { "OrgStoreObservationTests-\(UUID().uuidString)" }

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

    private func snapshot(_ org: String, pullRequests: [String], issues: [String] = []) -> OrgSnapshot {
        OrgSnapshot(
            orgLogin: org, fetchedAt: at(30), peopleFetchedAt: nil, fullFetchedAt: at(0), lookbackDays: 14, members: [person("sam")], teams: [],
            openPullRequests: pullRequests.map(pr), mergedPullRequests: [], issues: issues.map(issue), unreadableRepos: nil, outsideReposFetched: nil, warnings: []
        )
    }

    /// Runs `read` and returns a probe that fires when anything it read changes.
    private func watch(_ read: () -> Void) -> Probe {
        let probe = Probe()
        withObservationTracking(read) { probe.fired = true }
        return probe
    }

    private func loadedStore(_ directory: URL, pullRequests: PullRequestStore, issues: SharedIssueStore) async -> OrgStore {
        let cache = OrgSnapshotCache(directory: directory, pullRequests: pullRequests, issues: issues)
        await cache.save(snapshot("acme", pullRequests: ["a", "b"], issues: ["i"]))
        await cache.save(snapshot("beta", pullRequests: ["x"]))
        let store = OrgStore(auth: AuthStore(), activity: SyncActivity(), database: UserDatabase(), cache: cache)
        store.loadCached("acme")
        store.loadCached("beta")
        return store
    }

    @Test func editingOnePRInvalidatesOnlyItsReadersAndItsOrgsWholeOrgReaders() async {
        let directory = FileManager.default.temporaryDirectory.appending(path: uniqueFolder(), directoryHint: .isDirectory)
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        let issues = SharedIssueStore(folder: uniqueFolder())
        defer { try? FileManager.default.removeItem(at: directory); pullRequests.clear(); issues.clear() }
        let store = await loadedStore(directory, pullRequests: pullRequests, issues: issues)

        let edited = watch { _ = store.pullRequest(id: "a", org: "acme") }
        let sibling = watch { _ = store.pullRequest(id: "b", org: "acme") }
        let otherOrg = watch { _ = store.pullRequest(id: "x", org: "beta") }
        let orgList = watch { _ = store.openPullRequests(for: "acme") }
        let wholeSnapshot = watch { _ = store.snapshot(for: "acme") }
        let members = watch { _ = store.members(for: "acme") }
        let otherOrgList = watch { _ = store.openPullRequests(for: "beta") }
        let otherRevision = store.revision(for: "beta")
        let revision = store.revision(for: "acme")

        store.updatePullRequest("a", org: "acme") { $0.requestedReviewers = [person("lee")] }

        #expect(edited.fired, "the edited PR's reader")
        #expect(orgList.fired, "the edited org's list reader")
        #expect(wholeSnapshot.fired, "the edited org's whole-snapshot reader")
        #expect(!sibling.fired, "another PR's reader")
        #expect(!otherOrg.fired, "another org's single-PR reader")
        #expect(!otherOrgList.fired, "another org's list reader")
        #expect(!members.fired, "a reader of the org's members")
        #expect(store.revision(for: "acme") != revision)
        #expect(store.revision(for: "beta") == otherRevision)
        #expect(store.pullRequest(id: "a", org: "acme")?.requestedReviewers.map(\.login) == ["lee"])
        #expect(store.pullRequest(id: "b", org: "acme")?.requestedReviewers.isEmpty == true)
    }

    @Test func editingAnIssuesAssigneesLeavesPRAndMemberReadersAlone() async {
        let directory = FileManager.default.temporaryDirectory.appending(path: uniqueFolder(), directoryHint: .isDirectory)
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        let issues = SharedIssueStore(folder: uniqueFolder())
        defer { try? FileManager.default.removeItem(at: directory); pullRequests.clear(); issues.clear() }
        let store = await loadedStore(directory, pullRequests: pullRequests, issues: issues)

        let single = watch { _ = store.pullRequest(id: "a", org: "acme") }
        let list = watch { _ = store.openPullRequests(for: "acme") }
        let members = watch { _ = store.members(for: "acme") }
        let otherOrg = watch { _ = store.snapshot(for: "beta") }
        let whole = watch { _ = store.snapshot(for: "acme") }
        let revision = store.revision(for: "acme")
        let otherRevision = store.revision(for: "beta")

        store.recordAssignees("i", org: "acme", assignees: [person("kim")])

        #expect(store.snapshot(for: "acme")?.issues.first?.assignees.map(\.login) == ["kim"])
        #expect(whole.fired, "a reader of the issues")
        #expect(store.revision(for: "acme") != revision)
        #expect(!single.fired, "a single PR's reader")
        #expect(!list.fired, "a reader of the open PRs")
        #expect(!members.fired, "a reader of the members")
        #expect(!otherOrg.fired, "another org's reader")
        #expect(store.revision(for: "beta") == otherRevision)
    }

    @Test func anEditStillReachesTheSharedPullRequestStore() async {
        let directory = FileManager.default.temporaryDirectory.appending(path: uniqueFolder(), directoryHint: .isDirectory)
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        let issues = SharedIssueStore(folder: uniqueFolder())
        defer { try? FileManager.default.removeItem(at: directory); pullRequests.clear(); issues.clear() }
        let store = await loadedStore(directory, pullRequests: pullRequests, issues: issues)

        store.updatePullRequest("a", org: "acme") { $0.requestedReviewers = [person("lee")] }

        let stored = pullRequests.pullRequests(org: "acme")["a"]?.workloadPullRequest
        #expect(stored?.requestedReviewers.map(\.login) == ["lee"])
        #expect(pullRequests.pullRequests(org: "acme")["b"]?.workloadPullRequest?.requestedReviewers.isEmpty == true)
    }

    @Test func aWholesaleReplacementInvalidatesEveryReaderOfTheOrg() {
        let box = OrgBox(snapshot("acme", pullRequests: ["a", "b"]))
        let single = watch { _ = box.pullRequest(id: "a") }
        let members = watch { _ = box.base.members }
        let whole = watch { _ = box.snapshot }
        let revision = box.revision
        let before = box.revision

        box.replace(with: snapshot("acme", pullRequests: ["a"]))

        #expect(single.fired)
        #expect(members.fired)
        #expect(whole.fired)
        #expect(box.revision != revision)
        // One refresh is one revision step, not one per part replaced.
        #expect(box.revision == before + 1)
        #expect(box.pullRequest(id: "b") == nil)
    }

    @Test func addingAnOrgInvalidatesAReaderWaitingForIt() async {
        let directory = FileManager.default.temporaryDirectory.appending(path: uniqueFolder(), directoryHint: .isDirectory)
        let pullRequests = PullRequestStore(folder: uniqueFolder())
        let issues = SharedIssueStore(folder: uniqueFolder())
        defer { try? FileManager.default.removeItem(at: directory); pullRequests.clear(); issues.clear() }
        let cache = OrgSnapshotCache(directory: directory, pullRequests: pullRequests, issues: issues)
        await cache.save(snapshot("acme", pullRequests: ["a"]))
        let store = OrgStore(auth: AuthStore(), activity: SyncActivity(), database: UserDatabase(), cache: cache)

        let waiting = watch { _ = store.pullRequest(id: "a", org: "acme") }
        store.loadCached("acme")
        #expect(waiting.fired)
        #expect(store.pullRequest(id: "a", org: "acme") != nil)
    }
}
