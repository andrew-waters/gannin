import Foundation
import GanninRemote

/// Turns the store's sessions into what the phone is shown. Reads only.
@MainActor
struct RemoteSessionMirror {
    /// A snapshot has to fit in one frame.
    static let maxSessions = RemoteSnapshot.maxSessions
    static let maxTitle = 200
    static let maxMessage = 280

    let store: SessionStore

    /// Sessions waiting on you first, then working, then the rest, newest activity first.
    func sessions() -> [RemoteSession] {
        let ordered = store.sessions.values
            .map { (session: $0, mirrored: remoteSession($0), active: lastActive($0)) }
            .filter { Self.isListed($0.session, state: $0.mirrored.state, in: store) }
            .sorted { lhs, rhs in
                let (l, r) = (Self.rank(lhs.mirrored.state), Self.rank(rhs.mirrored.state))
                return l == r ? lhs.active > rhs.active : l < r
            }
            .prefix(Self.maxSessions)
            .map(\.mirrored)
        return RemoteSnapshot.fitting(ordered)
    }

    private func lastActive(_ session: CodeSession) -> Date {
        store.transcripts[session.id]?.lastActivity ?? session.createdAt
    }

    func remoteSession(_ session: CodeSession) -> RemoteSession {
        let id = session.id
        let kind = TabKind(session)
        let state = Self.state(store.state(id))
        // Read from what each poll recorded, not the terminal's screen, as this runs for every session.
        let mode = store.modes[id]
        let reply = store.transcripts[id]?.lastReply
        return RemoteSession(
            id: id.uuidString,
            reference: kind.reference ?? session.shortReference,
            title: String(kind.title.prefix(Self.maxTitle)),
            kind: kind.name,
            group: Self.group(session, in: store),
            state: state,
            mode: Self.mode(mode),
            modeLabel: mode?.label ?? "Unknown",
            canGoUnattended: store.remoteCanGoUnattended(id),
            prompt: store.remotePrompt(for: id),
            lastMessage: reply.map { String($0.prefix(Self.maxMessage)) },
            lastMessageCut: (reply?.count ?? 0) > Self.maxMessage,
            // A helper's PRs are its parent's, as the Mac's session list shows them.
            pullRequests: (store.pullRequestInfo[session.parentID ?? id] ?? [])
                .prefix(RemotePullRequest.maxPerSession)
                .map(Self.pullRequest),
            review: reviewSummary(session),
            finish: store.remoteFinish(id)
        )
    }

    /// Whether the phone lists the session. A finished review or ended plan (`archivedAt`) is
    /// history, kept on the Mac to read, not something to act on, and so are its helpers. A
    /// reviewer helper only reports back to the session that started it: a work session's (pair
    /// review, or Review in its activity) to that session, and a PR review workflow's
    /// specialists into the review's one result, which the review's own entry shows. So the
    /// phone lists one only while a prompt of its own waits on you.
    static func isListed(_ session: CodeSession, state: RemoteSessionState, in store: SessionStore) -> Bool {
        let owner = store.sessions[store.tabOwner(session.id)] ?? session
        guard session.archivedAt == nil, owner.archivedAt == nil else { return false }
        guard session.isHelper, session.isReviewer else { return true }
        return state == .needsYou
    }

    /// The section the Mac's session grid puts it in: a review's helper with its review, and a
    /// review whose latest result is posted under Awaiting author.
    static func group(_ session: CodeSession, in store: SessionStore) -> RemoteSessionGroup {
        guard store.isReviewTab(session.id) else { return .work }
        let owner = store.sessions[store.tabOwner(session.id)] ?? session
        return store.awaitsAuthor(owner) ? .awaitingAuthor : .review
    }

    static func pullRequest(_ pr: SessionPullRequest) -> RemotePullRequest {
        let state: RemotePullRequest.State = switch pr.state {
        case "MERGED": .merged
        case "CLOSED": .closed
        default: pr.isDraft ? .draft : .open
        }
        let decision: RemotePullRequest.Decision? = switch pr.reviewDecision {
        // GitHub keeps APPROVED through a re-request; the Mac says it no longer stands.
        case "APPROVED": pr.approvalStands == false ? .reviewRequired : .approved
        case "CHANGES_REQUESTED": .changesRequested
        case "REVIEW_REQUIRED": .reviewRequired
        default: nil
        }
        return RemotePullRequest(
            id: pr.id, reference: "\(pr.repo)#\(pr.number)", title: String(pr.title.prefix(maxTitle)), url: pr.url.absoluteString,
            state: state, decision: decision, conflicting: pr.mergeable == "CONFLICTING",
            checksFailed: pr.failed.count, checksPending: pr.pending.count,
            checksPassed: pr.checks.filter { $0.state == .passed }.count
        )
    }

    /// The result the review tab would post (`currentReview(of:)`) and what has gone to GitHub.
    private func reviewSummary(_ session: CodeSession) -> RemoteReviewSummary? {
        guard session.reviewOf != nil, let result = store.currentReview(of: session.id) else { return nil }
        let draft = store.reviewDraft(for: session.id)
        return RemoteReviewSummary(
            verdict: result.verdict.flatMap(RemoteReviewEvent.init(verdict:)),
            headline: result.headline.map { String($0.prefix(Self.maxTitle)) },
            risk: result.risk,
            effort: result.effort,
            findings: result.findings.count,
            posted: draft.posted == nil ? nil : draft.postedEvent.flatMap(RemoteReviewEvent.init(gitHubEvent:)) ?? .comment,
            postedAt: draft.posted == nil ? nil : draft.postedAt,
            postedLatest: draft.postedLatest,
            canPost: store.reviewIsFinal(session.id),
            canReviewAgain: store.canReviewAgain(session.id)
        )
    }

    static func state(_ state: SessionState) -> RemoteSessionState {
        switch state {
        case .starting: .starting
        case .working: .working
        case .needsYou: .needsYou
        case .idle: .idle
        case .exited: .exited
        case .stopped: .stopped
        }
    }

    static func mode(_ mode: ClaudeMode?) -> RemoteMode {
        switch mode {
        case .default: .attended
        case .auto: .unattended
        default: .other
        }
    }

    private static func rank(_ state: RemoteSessionState) -> Int {
        switch state {
        case .needsYou: 0
        case .working, .starting: 1
        case .idle: 2
        case .exited, .stopped: 3
        }
    }
}
