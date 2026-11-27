import Foundation
import GanninRemote
import Testing
@testable import Gannin

/// Which sessions the phone is sent.
@MainActor
struct RemoteSessionMirrorTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "RemoteSessionMirrorTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "RemoteSessionMirrorTests-\(UUID().uuidString)"
    private var defaults: UserDefaults { UserDefaults(suiteName: suite)! }

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: defaults)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        defaults.removePersistentDomain(forName: suite)
    }

    private func session(parent: UUID? = nil, reviewer: Bool = false, reviewOf number: Int? = nil) -> CodeSession {
        let issue = IssueReference(org: "acme", id: "I_1", number: 1, title: "Issue 1", repo: "acme/app",
                                   url: URL(string: "https://github.com/acme/app/issues/1")!)
        var made = CodeSession(id: UUID(), issue: issue, repo: "acme/harness", branch: "b1", createdAt: .now,
                               harnessRepo: "acme/harness", harnessPath: "~/Code/acme/harness")
        made.parentID = parent
        made.isReviewer = reviewer
        made.reviewOf = number.map {
            PullRequestReference(org: "acme", id: "PR_\($0)", number: $0, title: "PR \($0)", repo: "acme/app",
                                 url: URL(string: "https://github.com/acme/app/pull/\($0)")!)
        }
        return made
    }

    @Test func aWorkSessionsReviewerIsListedOnlyWhileItNeedsYou() {
        defer { clean() }
        let live = store()
        let work = session()
        let reviewer = session(parent: work.id, reviewer: true)
        let tester = session(parent: work.id)
        for made in [work, reviewer, tester] { live.add(made) }
        #expect(RemoteSessionMirror.isListed(work, state: .idle, in: live))
        #expect(!RemoteSessionMirror.isListed(reviewer, state: .working, in: live))
        #expect(!RemoteSessionMirror.isListed(reviewer, state: .idle, in: live))
        #expect(RemoteSessionMirror.isListed(reviewer, state: .needsYou, in: live))
        // A helper that isn't a reviewer does work of its own.
        #expect(RemoteSessionMirror.isListed(tester, state: .working, in: live))
    }

    @Test func aPullRequestReviewsStepsAreListed() {
        defer { clean() }
        let live = store()
        let review = session(reviewer: true, reviewOf: 7)
        let step = session(parent: review.id, reviewer: true, reviewOf: 7)
        for made in [review, step] { live.add(made) }
        #expect(RemoteSessionMirror.isListed(review, state: .working, in: live))
        #expect(RemoteSessionMirror.isListed(step, state: .working, in: live))
    }
}
