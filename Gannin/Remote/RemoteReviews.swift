import Foundation
import GanninRemote

extension RemoteReviewEvent {
    /// From a review result's verdict (`approve`, `request_changes`, `comment`).
    init?(verdict: String) {
        switch verdict {
        case "approve": self = .approve
        case "request_changes": self = .requestChanges
        case "comment": self = .comment
        default: return nil
        }
    }

    /// From the kind GitHub is sent (`APPROVE`, `REQUEST_CHANGES`, `COMMENT`).
    init?(gitHubEvent: String) {
        switch gitHubEvent {
        case "APPROVE": self = .approve
        case "REQUEST_CHANGES": self = .requestChanges
        case "COMMENT": self = .comment
        default: return nil
        }
    }

    var gitHubEvent: String {
        switch self {
        case .approve: "APPROVE"
        case .requestChanges: "REQUEST_CHANGES"
        case .comment: "COMMENT"
        }
    }
}

/// Reviews from the phone: a preview of what posting sends, and the post. Both go through the
/// store's posting (`reviewPostPlan`, `submitReview`), as Post Review does on the Mac.
extension SessionStore {
    func remoteIsReview(_ id: UUID) -> Bool { sessions[id]?.reviewOf != nil }

    /// Review Again through the Mac's own path (`reviewAgainByHand`), which checks again that
    /// claude can be asked now.
    func remoteReviewAgain(_ id: UUID) async -> RemoteResult {
        guard remoteIsReview(id) else { return .refused(reason: .notAReview) }
        guard canReviewAgain(id) else {
            return .refused(reason: [.starting, .working, .needsYou].contains(state(id)) ? .reviewBusy : .notRunning)
        }
        return await reviewAgainByHand(id) ? .ok : .refused(reason: .reviewBusy)
    }

    func remoteSetFindingDismissed(_ key: String, dismissed: Bool, for id: UUID) -> Bool {
        setFindingDismissed(key, dismissed: dismissed, for: id)
    }

    func remoteReviewPreview(_ id: UUID, fresh: Bool) async -> RemoteReviewPreviewResult {
        guard remoteIsReview(id) else { return .refused(reason: .notAReview) }
        guard reviewIsFinal(id) else { return .refused(reason: .reviewNotReady) }
        let fetch: ReviewPostFetch
        if !fresh, let kept = reviewPostFetches[id] {
            fetch = kept
        } else {
            do {
                fetch = try await fetchForPosting(id)
            } catch {
                return .failed(message: "Couldn't read the pull request from GitHub: \(error.localizedDescription)")
            }
        }
        return .ready(preview: remotePreview(id, plan: reviewPostPlan(id, fetch: fetch)).fitted())
    }

    func remotePostReview(_ id: UUID, event: RemoteReviewEvent, revision: String) async -> RemoteResult {
        guard remoteIsReview(id) else { return .refused(reason: .notAReview) }
        guard reviewIsFinal(id) else { return .refused(reason: .reviewNotReady) }
        // Checked before the fetch too, so a second tap doesn't fetch while the first posts.
        guard !postingReviews.contains(id) else { return .refused(reason: .posting) }
        // Always read afresh: the comments and the head commit as GitHub has them now are what
        // the revision is compared against, so anything new since the preview stops the post.
        let plan: ReviewPostPlan
        do {
            plan = reviewPostPlan(id, fetch: try await fetchForPosting(id))
        } catch {
            return .failed(message: "Couldn't read the pull request from GitHub: \(error.localizedDescription)")
        }
        guard plan.revision == revision else { return .refused(reason: .reviewChanged) }
        if event != .comment, isOwnPullRequest(plan.pull) { return .refused(reason: .ownPullRequest) }
        // As Post Review's button: nothing to send unless it approves.
        if event != .approve, plan.inline.isEmpty, plan.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return .refused(reason: .invalid)
        }
        switch await submitReview(id, event: event.gitHubEvent, body: plan.body, inline: plan.inline, commit: plan.pull.headSHA, threads: plan.threads) {
        case .posted(_, let unresolved):
            guard !unresolved.isEmpty else { return .ok }
            let count = unresolved.count
            return .failed(message: "The review is posted, but GitHub didn't resolve \(count == 1 ? "1 thread" : "\(count) threads"). Resolve \(count == 1 ? "it" : "them") on the Mac or on GitHub.")
        case .alreadyPosted:
            return .refused(reason: .alreadyPosted)
        case .busy:
            return .refused(reason: .posting)
        case .failed(let message):
            return .failed(message: message)
        }
    }

    /// The plan as the phone shows it: each finding where posting puts it. Left out is decided by
    /// `saidFindingKeys`, the test `comments(for:draft:)` makes, so the phone lists what goes.
    private func remotePreview(_ id: UUID, plan: ReviewPostPlan) -> RemoteReviewPreview {
        let review = currentReview(of: id)
        let draft = reviewDraft(for: id)
        let said = plan.pull.saidFindingKeys(in: review, draft: draft)
        let findings = (review?.findings ?? []).map { finding -> RemoteFinding in
            let decision = draft.decisions[finding.key]
            var text = finding.comment
            if case .edited(let edited) = decision { text = edited }
            let placement: RemoteFinding.Placement
            var saidBy: String?
            if decision == .dismissed {
                placement = .dismissed
            } else if said.contains(finding.key) {
                placement = .leftOut
                saidBy = plan.omitted.first { $0.path == finding.path && $0.comment == text }?.author
            } else if let line = finding.line, plan.pull.files.first(where: { $0.path == finding.path })?.hasLine(line, isOld: false) == true {
                placement = .inline
            } else {
                placement = .body
            }
            return RemoteFinding(key: finding.key, path: finding.path, line: finding.line, severity: finding.severity, comment: text, placement: placement, saidBy: saidBy)
        }
        // What's posted first, so a preview cut to fit loses dismissed and left-out findings first.
        let order: [RemoteFinding.Placement: Int] = [.inline: 0, .body: 1, .leftOut: 2, .dismissed: 3]
        let reference = sessions[id]?.reviewOf.map { "\($0.repo)#\($0.number)" } ?? ""
        return RemoteReviewPreview(
            revision: plan.revision,
            reference: reference,
            summary: review?.summary ?? "",
            isOwnPullRequest: isOwnPullRequest(plan.pull),
            suggested: RemoteReviewEvent(gitHubEvent: suggestedReviewEvent(id, pull: plan.pull)) ?? .comment,
            outOfDate: reviewChangesSincePost(id),
            commentCheckFailed: plan.pull.existingCommentsError,
            findings: findings.enumerated().sorted { (order[$0.element.placement]!, $0.offset) < (order[$1.element.placement]!, $1.offset) }.map(\.element),
            ownComments: draft.comments.filter(plan.pull.canPost).count,
            threads: plan.threads.map { RemoteThread(path: $0.path, line: $0.line, body: $0.body) }
        )
    }
}
