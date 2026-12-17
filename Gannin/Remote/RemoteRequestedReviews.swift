import Foundation
import GanninRemote

/// The reviews asked of you, as the phone is shown them, and starting one from the phone the way
/// Review with Claude does on the Mac: in the harness `SessionStore.requestedReviewHarness` picks,
/// as a review started by hand, never an automatic one (automatic runs may post by themselves).
@MainActor
struct RemoteRequestedReviews {
    let store: SessionStore
    /// The requests found by the Mac's last check, less those dismissed (`EngineerWatch.waitingReviews`).
    let waiting: () -> [EngineerWatch.PullRequestItem]
    /// Where Review with Claude would run the PR's review; nil when nowhere.
    let harness: (PullRequestReference) -> (setup: HarnessConfig, path: String)?
    /// Why the PR's review can't run, for one `harness` has no place for.
    let unavailable: (PullRequestReference) -> String

    static func live(store: SessionStore, watch: EngineerWatch, configs: OrgConfigStore) -> RemoteRequestedReviews {
        RemoteRequestedReviews(
            store: store,
            waiting: { watch.waitingReviews },
            harness: { SessionStore.requestedReviewHarness(of: $0, configs: configs) },
            unavailable: { pr in
                SessionStore.unavailable(org: pr.org, harness: configs.baseConfig(for: pr.org).harness(covering: [pr.repo]), what: "Reviews")
                    ?? "The project covering \(pr.repo) isn't checked out on this Mac."
            }
        )
    }

    /// Requests whose PR has no review, or only a finished one (starting that resumes it). A review
    /// not finished is listed as a session of its own.
    func requests() -> [RemoteReviewRequest] {
        let requests = waiting()
            .filter { pr in store.review(of: pr.id).map { $0.archivedAt != nil } ?? true }
            .prefix(RemoteReviewRequest.maxRequests)
            .map { pr in
                RemoteReviewRequest(
                    id: pr.id, reference: "\(pr.repo)#\(pr.number)", title: String(pr.title.prefix(RemoteReviewRequest.maxTitle)),
                    url: pr.url.absoluteString, author: pr.author, isDraft: pr.isDraft, updatedAt: pr.updatedAt,
                    cannotStart: harness(pr.reference) == nil ? unavailable(pr.reference) : nil
                )
            }
        return RemoteList.fitting(Array(requests)) { .reviewRequests(requests: $0) }
    }

    /// Starts the review of a PR still asking for yours. One it already has is returned as it is,
    /// or resumed if it was finished. Its tab is added on the Mac without being shown, and its
    /// Claude Code started, as nothing on the Mac is opening it.
    func start(_ pullRequestID: String) async -> RemoteStartReviewResult {
        guard let pr = waiting().first(where: { $0.id == pullRequestID })?.reference else { return .refused(reason: .notRequested) }
        if let existing = store.review(of: pr.id) {
            if existing.archivedAt != nil {
                store.update(existing.id) { $0.archivedAt = nil }
                launch(existing.id)
            }
            return .started(session: existing.id.uuidString)
        }
        guard let place = harness(pr) else { return .refused(reason: .noProject) }
        let session = await store.startReview(of: pr, harness: place.setup, harnessPath: place.path, reveals: false)
        launch(session.id)
        return .started(session: session.id.uuidString)
    }

    private func launch(_ id: UUID) {
        guard let session = store.sessions[id] else { return }
        store.addTab(id, after: nil)
        _ = store.open(session)
    }
}
