import Foundation
import Testing
@testable import Gannin

/// Showing a session's tab reads its PRs again unless they were read a moment
/// ago. The store has no GitHub sign-in here, so a read that does happen
/// returns false and one that is skipped returns true.
@MainActor
struct SessionPullRequestReadTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "SessionPullRequestReadTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "SessionPullRequestReadTests-\(UUID().uuidString)"

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: UserDefaults(suiteName: suite)!)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
    }

    private func session(pullRequests: [URL]) -> CodeSession {
        let issue = IssueReference(org: "acme", id: "I_1", number: 1, title: "Issue 1", repo: "acme/app",
                                   url: URL(string: "https://github.com/acme/app/issues/1")!)
        return CodeSession(id: UUID(), issue: issue, repo: "acme/harness", branch: "b1", createdAt: .now,
                           pullRequests: pullRequests, harnessRepo: "acme/harness", harnessPath: "~/Code/acme/harness")
    }

    private let first = URL(string: "https://github.com/acme/app/pull/1")!
    private let second = URL(string: "https://github.com/acme/app/pull/2")!

    @Test func aReadUnderTheAgeWithTheSamePullRequestsIsSkipped() async {
        defer { clean() }
        let live = store()
        let made = session(pullRequests: [first])
        live.add(made)
        live.lastPullRequestRead[made.id] = ([first], .now.addingTimeInterval(-10))
        #expect(await live.refreshPullRequests(made.id, unlessReadWithin: 60))
    }

    @Test func anOlderReadIsMadeAgain() async {
        defer { clean() }
        let live = store()
        let made = session(pullRequests: [first])
        live.add(made)
        live.lastPullRequestRead[made.id] = ([first], .now.addingTimeInterval(-120))
        #expect(await live.refreshPullRequests(made.id, unlessReadWithin: 60) == false)
    }

    @Test func aPullRequestTheLastReadLackedIsReadAtOnce() async {
        defer { clean() }
        let live = store()
        let made = session(pullRequests: [first, second])
        live.add(made)
        live.lastPullRequestRead[made.id] = ([first], .now.addingTimeInterval(-1))
        #expect(await live.refreshPullRequests(made.id, unlessReadWithin: 60) == false)
    }

    @Test func aSessionNeverReadIsRead() async {
        defer { clean() }
        let live = store()
        let made = session(pullRequests: [first])
        live.add(made)
        #expect(await live.refreshPullRequests(made.id, unlessReadWithin: 60) == false)
    }
}
