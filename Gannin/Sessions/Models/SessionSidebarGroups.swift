import Foundation

/// How an org's sessions split into the sidebar's groups, apart from Ask and
/// Design and Refine, which `SessionStore` orders by activity.
struct SessionSidebarGroups: Equatable {
    /// An issue's own sessions, not helpers, reviews, a review's steps
    /// (`reviewStep`), planning, Ask or Refine.
    var issues: [CodeSession]
    /// Active reviews that still need posting, in the order `sessions` came
    /// in, then finished ones, most recently archived first.
    var reviews: [CodeSession]
    /// The finished reviews alone, most recently archived first.
    var finishedReviews: [CodeSession]
    /// Active reviews whose latest result is posted: they wait on the author.
    var awaitingAuthor: [CodeSession]
    /// Planning sessions not yet archived.
    var planning: [CodeSession]

    /// - Parameters:
    ///   - active: The org's sessions that aren't archived, in the order the
    ///     groups keep (`SessionStore.activeSessions(for:)` gives newest first).
    ///   - archived: The org's archived sessions. Only finished reviews are
    ///     listed from them.
    ///   - awaitsAuthor: Whether a review's latest result is already posted.
    init(active: [CodeSession], archived: [CodeSession], awaitsAuthor: (CodeSession) -> Bool) {
        issues = active.filter {
            !$0.isPullRequestReview && !$0.isHelper && $0.reviewStep == nil && !$0.isPlanning && !$0.isAsk && !$0.isRefine
        }
        let activeReviews = active.filter { $0.isPullRequestReview && !$0.isHelper }
        let finished = archived.filter { $0.isPullRequestReview && !$0.isHelper }
            .sorted { ($0.archivedAt ?? .distantPast) > ($1.archivedAt ?? .distantPast) }
        reviews = activeReviews.filter { !awaitsAuthor($0) } + finished
        finishedReviews = finished
        awaitingAuthor = activeReviews.filter(awaitsAuthor)
        planning = active.filter { $0.isPlanning }
    }
}
