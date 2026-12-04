import Foundation
import GanninRemote

extension SessionStore {
    /// How the Mac would let the session be finished now, or nil when it wouldn't. The phone is
    /// offered this, and a finish it sends is checked against it again, so the two can't differ.
    ///
    /// A PR review finishes into the history (Finish), a plan by End Plan, before anything
    /// else: Finish and Clean Up would remove a plan's worktree, which its `planning.json` is
    /// read from. Any other session, bar a helper or an Ask, gets Finish and Clean Up only when
    /// the Mac's Issue panel offers it: every PR merged or closed, or three days quiet.
    func remoteFinish(_ id: UUID) -> RemoteFinish? {
        guard let session = sessions[id], session.archivedAt == nil, !session.isHelper else { return nil }
        if session.isPullRequestReview { return .review }
        if session.isPlanning { return .plan }
        if session.isAsk { return nil }
        if isFinished(id) { return .merged }
        if isStale(session) { return .stale }
        return nil
    }

    /// Finishes the session as `kind` says, if that is still how the Mac would finish it.
    func remoteFinish(_ id: UUID, as kind: RemoteFinish) async -> RemoteResult {
        guard !remoteFinishing.contains(id) else { return .refused(reason: .finishing) }
        guard remoteFinish(id) == kind else { return .refused(reason: .cannotFinish) }
        remoteFinishing.insert(id)
        defer { remoteFinishing.remove(id) }
        switch kind {
        case .review:
            guard !postingReviews.contains(id) else { return .refused(reason: .posting) }
            await archiveReview(id)
        case .plan:
            endPlan(id)
        case .merged, .stale:
            do {
                try await finish(id)
            } catch {
                // `finish` ends claude and its helpers before it removes the worktrees.
                return .failed(message: "Claude was stopped, but the worktrees couldn't be removed, so the session is kept: \(error.localizedDescription)")
            }
        }
        return .ok
    }
}
