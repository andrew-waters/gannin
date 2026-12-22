import Foundation

/// A merged PR with the timestamps cycle-time metrics are built from.
nonisolated struct MetricPullRequest: Codable, Hashable, Identifiable, Sendable {
    let id: String
    let number: Int
    let title: String
    let url: URL
    let repo: String
    let author: Person?
    let authorIsBot: Bool
    let createdAt: Date
    let mergedAt: Date
    /// Author date of the earliest commit on the PR.
    let firstCommitAt: Date?
    /// When a draft was marked ready; nil if it was never a draft.
    let readyAt: Date?
    /// Submitted reviews by humans other than the author, oldest first.
    /// A var so excluded reviewers can be filtered out before deriving metrics.
    var reviews: [MetricReview]
    /// Review requests to individual users, in the order they were made.
    var reviewRequests: [MetricReviewRequest]
    let additions: Int
    let deletions: Int
    /// Files the PR changed; nil for PRs stored before it was fetched (the
    /// history isn't fetched again for it).
    var changedFiles: Int? = nil
    /// When GitHub last updated it; nil for PRs stored before it was fetched.
    var updatedAt: Date? = nil
    /// The branch it was merged from, which CI runs are matched on once
    /// GitHub stops linking them; nil for PRs stored before it was fetched.
    var headRef: String? = nil
    /// When the PR started waiting for review.
    var reviewableAt: Date { readyAt ?? createdAt }

    /// Reviews submitted up to the merge; later ones don't affect timing.
    var reviewsBeforeMerge: [MetricReview] { reviews.filter { $0.submittedAt <= mergedAt } }

    var firstReviewAt: Date? { reviewsBeforeMerge.first?.submittedAt }
    var firstReviewer: String? { reviewsBeforeMerge.first?.login }
    /// The last approval before merge, so a PR approved, changed and
    /// re-approved counts the changes as rework rather than merge time.
    var approvedAt: Date? { reviewsBeforeMerge.last { $0.state == "APPROVED" }?.submittedAt }

    /// Distinct reviewers, in the order they first reviewed.
    var reviewers: [String] {
        var logins: [String] = []
        for review in reviews where !logins.contains(review.login) { logins.append(review.login) }
        return logins
    }
}

nonisolated struct MetricReviewRequest: Codable, Hashable, Sendable {
    let login: String
    let requestedAt: Date
    /// Set when the request was withdrawn before they reviewed.
    var removedAt: Date?
}

nonisolated struct MetricReview: Codable, Hashable, Sendable {
    let login: String
    let state: String
    let submittedAt: Date
}

/// Per-org metrics history kept on disk. Merged PRs are fetched once and
/// topped up on each sync; opened counts are cheap and refetched.
nonisolated struct MetricsHistory: Codable {
    /// Bumped when the stored PR shape gains fields, so older histories are
    /// dropped and fetched again rather than half-filled.
    static let currentFormat = 5

    var formatVersion: Int?
    let orgLogin: String
    /// Merged PRs are complete from this date to `syncedAt`.
    var coveredFrom: Date
    var syncedAt: Date
    /// Kept in `PullRequestStore`, not in the history's own file.
    var pullRequests: [String: MetricPullRequest] = [:]
    /// PRs opened per week, keyed by the week's start.
    var openedPerWeek: [Date: Int]
    /// Set once the PRs stored before `changedFiles` was fetched have been
    /// looked up for it, so those GitHub can't find aren't asked for again.
    var filledChangedFiles: Bool?
    /// The same for `headRef`.
    var filledHeadRefs: Bool?
    /// How many PRs the store held for this history when it was saved, so a
    /// store that has since been cleared isn't taken as covering them.
    var storedCount: Int?

    enum CodingKeys: String, CodingKey {
        case formatVersion, orgLogin, coveredFrom, syncedAt, openedPerWeek, filledChangedFiles, filledHeadRefs, storedCount
    }

    /// The format before PRs moved to `PullRequestStore`, read to carry them over.
    struct Legacy: Decodable {
        static let format = 4
        var formatVersion: Int?
        var pullRequests: [String: MetricPullRequest]
    }

    /// Stored PRs still without a file count.
    var lackingChangedFiles: [String] {
        filledChangedFiles == true ? [] : pullRequests.values.filter { $0.changedFiles == nil }.map(\.id)
    }

    /// Stored PRs still without a head branch.
    var lackingHeadRefs: [String] {
        filledHeadRefs == true ? [] : pullRequests.values.filter { $0.headRef == nil }.map(\.id)
    }
}
