import Foundation
import GanninRemote
import Testing
@testable import Gannin

/// Which reviews asked of you the phone is offered, and what starting one refuses.
@MainActor
struct RemoteRequestedReviewsTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "RemoteRequestedReviewsTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "RemoteRequestedReviewsTests-\(UUID().uuidString)"
    private var defaults: UserDefaults { UserDefaults(suiteName: suite)! }

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: defaults)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        defaults.removePersistentDomain(forName: suite)
    }

    private func item(_ number: Int, repo: String = "acme/app", title: String? = nil) -> EngineerWatch.PullRequestItem {
        EngineerWatch.PullRequestItem(
            id: "PR_\(number)", repo: repo, number: number, title: title ?? "PR \(number)",
            url: URL(string: "https://github.com/\(repo)/pull/\(number)")!, author: "sam", isDraft: false,
            createdAt: Date(timeIntervalSince1970: 1_800_000_000), updatedAt: Date(timeIntervalSince1970: 1_800_000_100),
            review: nil, checks: nil, mergeable: nil
        )
    }

    /// A review of `pr`, as `startReview` makes one.
    private func review(of pr: EngineerWatch.PullRequestItem) -> CodeSession {
        let reference = pr.reference
        var made = CodeSession(
            id: UUID(), issue: IssueReference(org: reference.org, id: reference.id, number: reference.number, title: reference.title, repo: reference.repo, url: reference.url),
            repo: "acme/harness", branch: "review", createdAt: .now, harnessRepo: "acme/harness", harnessPath: "~/Code/acme/harness"
        )
        made.isReviewer = true
        made.reviewOf = reference
        return made
    }

    /// Only `acme/app` has a project to run in.
    private func requested(_ live: SessionStore, _ items: [EngineerWatch.PullRequestItem]) -> RemoteRequestedReviews {
        RemoteRequestedReviews(
            store: live,
            waiting: { items },
            harness: { $0.repo == "acme/app" ? (HarnessConfig(repo: "acme/harness"), "~/Code/acme/harness") : nil },
            unavailable: { "No project covers \($0.repo)." }
        )
    }

    @Test func aRequestWithAReviewRunningIsLeftOutAndOneFinishedIsOfferedAgain() {
        defer { clean() }
        let live = store()
        let (running, finished, fresh) = (item(1), item(2), item(3))
        live.add(review(of: running))
        var done = review(of: finished)
        done.archivedAt = .now
        live.add(done)
        #expect(requested(live, [running, finished, fresh]).requests().map(\.id) == ["PR_2", "PR_3"])
    }

    @Test func aRequestNoProjectCoversSaysWhy() {
        defer { clean() }
        let requests = requested(store(), [item(1), item(2, repo: "acme/other")]).requests()
        #expect(requests.map(\.cannotStart) == [nil, "No project covers acme/other."])
        #expect(requests[0].reference == "acme/app#1")
        #expect(requests[0].url == "https://github.com/acme/app/pull/1")
    }

    @Test func requestsAreCappedAndTheirTitlesCut() {
        defer { clean() }
        let long = String(repeating: "t", count: RemoteReviewRequest.maxTitle * 2)
        let items = (1...(RemoteReviewRequest.maxRequests + 5)).map { item($0, title: long) }
        let requests = requested(store(), items).requests()
        #expect(requests.count == RemoteReviewRequest.maxRequests)
        #expect(requests.allSatisfy { $0.title.count == RemoteReviewRequest.maxTitle })
    }

    @Test func startingARequestThatIsGoneOrHasNowhereToRunIsRefused() async {
        defer { clean() }
        let live = store()
        let reviews = requested(live, [item(1, repo: "acme/other")])
        #expect(await reviews.start("PR_9") == .refused(reason: .notRequested))
        #expect(await reviews.start("PR_1") == .refused(reason: .noProject))
        #expect(live.sessions.isEmpty)
    }

    @Test func startingARequestWhoseReviewIsRunningAnswersWithThatReview() async {
        defer { clean() }
        let live = store()
        let pr = item(1)
        let running = review(of: pr)
        live.add(running)
        #expect(await requested(live, [pr]).start("PR_1") == .started(session: running.id.uuidString))
        #expect(live.sessions.keys.count == 1)
    }
}
