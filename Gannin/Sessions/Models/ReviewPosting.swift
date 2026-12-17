import CryptoKit
import Foundation

/// A PR as fetched to post a review on it, with the viewer's threads the review says are dealt with.
struct ReviewPostFetch {
    var pull: ReviewedPullRequest
    var threads: [ReviewThread]
}

/// What posting a review sends to GitHub, worked out from the PR as last fetched.
struct ReviewPostPlan {
    let pull: ReviewedPullRequest
    /// Inline comments GitHub will take: findings kept or edited on lines the diff shows, and the reviewer's own.
    let inline: [[String: Any]]
    /// Findings on no line the diff shows, which go in the body.
    let general: [SessionTranscript.Finding]
    /// Findings the PR already says, which aren't posted.
    let omitted: [ReviewedPullRequest.Omitted]
    let body: String
    /// The viewer's unresolved threads the review says are dealt with, resolved after posting.
    let threads: [ReviewThread]

    /// Names exactly what would be posted: the inline comments, the body, the commit and the
    /// threads. SHA-256 of a fixed encoding, so the same plan gives the same revision across
    /// launches (`Hasher` is seeded per process, and dictionaries have no key order).
    var revision: String {
        var hash = SHA256()
        let comments = (try? JSONSerialization.data(withJSONObject: inline, options: [.sortedKeys])) ?? Data()
        for part in [comments, Data(body.utf8), Data(pull.headSHA.utf8), Data(threads.map(\.id).sorted().joined(separator: ",").utf8)] {
            hash.update(data: Data("\(part.count):".utf8))
            hash.update(data: part)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

/// How a post went.
enum ReviewSubmission {
    /// On GitHub; `unresolved` are the threads GitHub wouldn't resolve.
    case posted(URL?, unresolved: [ReviewThread])
    /// The viewer already has this review on GitHub, so it wasn't sent again.
    case alreadyPosted(PostedReview)
    /// Another post of this review is under way.
    case busy
    case failed(String)
}

extension SessionStore {
    /// A review's draft as kept with the session, whether or not its tab has loaded it since launch.
    func reviewDraft(for id: UUID) -> ReviewDraft {
        reviewDrafts[id] ?? sessions[id]?.reviewDraft ?? ReviewDraft()
    }

    /// Whether the review's result is the one to post: there is one, and a workflow run has
    /// finished (until then the lead's own round stands in for the merged result).
    func reviewIsFinal(_ id: UUID) -> Bool {
        guard currentReview(of: id) != nil, let session = sessions[id] else { return false }
        return session.reviewRun == nil || session.reviewRun?.finishedAt != nil
    }

    /// Why the review may not match the PR now, if Gannin knows: what the watch has seen since
    /// it ran, or Claude still working in the session (Review Again clears the watch's counts
    /// as it starts, and nothing tells a re-review from any other prompt).
    func reviewChangesSincePost(_ id: UUID) -> String? {
        if let changes = sessions[id]?.watch?.changes { return changes }
        return state(id) == .working ? "Claude is still working on this review" : nil
    }

    /// GitHub won't take an approval or a change request on the viewer's own PR.
    func isOwnPullRequest(_ pull: ReviewedPullRequest) -> Bool {
        guard let me = viewerLogin(), let author = pull.author else { return false }
        return me.caseInsensitiveCompare(author) == .orderedSame
    }

    /// The kind Post Review starts on: Claude's verdict, except Comment on the viewer's own PR
    /// and on a review older than the PR's latest commits (not an approval of commits it hasn't seen).
    func suggestedReviewEvent(_ id: UUID, pull: ReviewedPullRequest) -> String {
        let isStale = sessions[id]?.watch?.hasNewCommits == true
        return switch isOwnPullRequest(pull) || isStale ? nil : currentReview(of: id)?.verdict {
        case "approve": "APPROVE"
        case "request_changes": "REQUEST_CHANGES"
        default: "COMMENT"
        }
    }

    /// The plan for posting the review against `fetch`, with the draft as it is now.
    func reviewPostPlan(_ id: UUID, fetch: ReviewPostFetch) -> ReviewPostPlan {
        var pull = fetch.pull
        pull.viewer = viewerLogin()
        let review = currentReview(of: id)
        let (inline, general, omitted) = pull.comments(for: review, draft: reviewDraft(for: id))
        let body = ReviewedPullRequest.body(summary: review?.summary ?? "", general: general)
        return ReviewPostPlan(pull: pull, inline: inline, general: general, omitted: omitted, body: body, threads: fetch.threads)
    }

    /// Fetches the PR afresh, with its current comments and reviews, and keeps it for
    /// `reviewPostFetches`. Failing to read the comments doesn't fail the fetch: the PR's
    /// `existingCommentsError` says so, as Post Review shows it.
    func fetchForPosting(_ id: UUID) async throws -> ReviewPostFetch {
        guard let reference = sessions[id]?.reviewOf, let api = api() else { throw ReviewPostError.unavailable }
        let ids = currentReview(of: id)?.resolved ?? []
        // Read alongside the PR, not after it, so the wait is the PR's alone.
        async let threadsRead: [ReviewThread] = ids.isEmpty ? [] : ((try? api.resolvableThreads(ids, pullRequest: reference.id)) ?? [])
        let pull = try await RequestLimiter.interactive {
            try await api.reviewedPullRequest(repo: reference.repo, number: reference.number, lenientComments: true)
        }
        let fetch = ReviewPostFetch(pull: pull, threads: await threadsRead)
        reviewPostFetches[id] = fetch
        return fetch
    }

    /// Posts the review and does what follows a post: notes it in the draft, tells the
    /// workload, resolves `threads` and records the review in the harness.
    ///
    /// The one way a review the reviewer chose goes to GitHub, from Post Review on the Mac and
    /// from the phone. The caller has shown what goes (`inline`, `body`, `event`) and had it
    /// confirmed, and has compared the comments against the PR's latest ones. A review the
    /// viewer already has on GitHub (`PostedReview.repeated`) isn't sent again; failing to
    /// look that up doesn't block posting.
    func submitReview(_ id: UUID, event: String, body: String, inline: [[String: Any]], commit: String, threads: [ReviewThread]) async -> ReviewSubmission {
        guard let reference = sessions[id]?.reviewOf, let api = api() else { return .failed("Gannin isn't signed in to GitHub.") }
        guard postingReviews.insert(id).inserted else { return .busy }
        defer { postingReviews.remove(id) }
        if let mine = try? await api.myReviews(repo: reference.repo, number: reference.number),
           let same = PostedReview.repeated(in: mine, event: event, commit: commit, body: body) {
            notePosted(id, url: same.url ?? reference.url, at: same.submittedAt, event: event)
            return .alreadyPosted(same)
        }
        let url: URL?
        do {
            url = try await api.postReview(repo: reference.repo, number: reference.number, commit: commit, event: event, body: body, comments: inline)
        } catch {
            return .failed("GitHub didn't take it: \(error.localizedDescription)")
        }
        notePosted(id, url: url ?? reference.url, at: .now, event: event)
        // Its diff is no longer needed: another post reads the PR afresh.
        reviewPostFetches[id] = nil
        onReviewPosted(reference, event)
        let unresolved = await resolveReviewThreads(threads)
        // The record is a by-product: it never holds up the reply.
        Task { await recordReview(id, posting: true) }
        return .posted(url, unresolved: unresolved)
    }

    /// Resolves each thread; returns those GitHub didn't.
    func resolveReviewThreads(_ threads: [ReviewThread]) async -> [ReviewThread] {
        guard let api = api() else { return threads }
        var failed: [ReviewThread] = []
        for thread in threads {
            do {
                try await api.resolveReviewThread(thread.id)
            } catch {
                failed.append(thread)
            }
        }
        return failed
    }

    /// Dismisses a finding of the review, or brings it back, as the review tab's Dismiss does.
    /// Bringing back an edited finding isn't possible from here: it keeps its edit.
    func setFindingDismissed(_ key: String, dismissed: Bool, for id: UUID) -> Bool {
        guard currentReview(of: id)?.findings.contains(where: { $0.key == key }) == true else { return false }
        var draft = reviewDraft(for: id)
        if dismissed {
            draft.decisions[key] = .dismissed
        } else if draft.decisions[key] == .dismissed {
            draft.decisions[key] = nil
        }
        reviewDrafts[id] = draft
        return true
    }

    private func notePosted(_ id: UUID, url: URL?, at date: Date, event: String) {
        var draft = reviewDraft(for: id)
        draft.posted = url
        draft.postedAt = date
        draft.postedEvent = event
        reviewDrafts[id] = draft
    }
}

enum ReviewPostError: LocalizedError {
    case unavailable

    var errorDescription: String? {
        switch self {
        case .unavailable: "Gannin isn't signed in to GitHub, or the review has gone."
        }
    }
}
