import Foundation

/// What the phone knows of a Mac's sessions, built up from what the Mac sends.
public struct RemoteSessionsState: Sendable, Equatable {
    public private(set) var macName: String?
    public private(set) var sessions: [RemoteSession] = []
    /// Whether the Mac has sent its sessions yet. It says hello first, so until then an empty
    /// `sessions` means not loaded, not that there are none.
    public private(set) var hasSnapshot = false
    /// Reviews asked of you that the phone can start, listed under Reviews.
    public private(set) var reviewRequests: [RemoteReviewRequest] = []
    /// Your open pull requests, as the Mac's Inbox lists them; nil until the Mac has sent them.
    public private(set) var ownPullRequests: [RemoteOwnPullRequest]?
    /// The open issues assigned to you, as the Mac's Inbox lists them; nil until the Mac has sent them.
    public private(set) var ownIssues: [RemoteOwnIssue]?

    public init() {}

    public mutating func apply(_ message: ServerMessage) {
        switch message {
        case .hello(let name):
            macName = name
        case .snapshot(let list):
            sessions = list
            hasSnapshot = true
        case .sessionChanged(let session):
            if let index = sessions.firstIndex(where: { $0.id == session.id }) {
                sessions[index] = session
            } else {
                sessions.append(session)
            }
        case .sessionRemoved(let id):
            sessions.removeAll { $0.id == id }
        case .reviewRequests(let requests):
            reviewRequests = requests
        case .ownPullRequests(let pullRequests):
            ownPullRequests = pullRequests
        case .ownIssues(let issues):
            ownIssues = issues
        case .result, .reviewPreview, .fullMessage, .reviewStarted, .issueStarted, .heartbeat, .pairChallenge, .pairAccepted, .pairRejected:
            break
        }
    }

    public func session(id: String) -> RemoteSession? {
        sessions.first { $0.id == id }
    }

    public var needsYou: [RemoteSession] {
        sessions.filter { $0.state == .needsYou }
    }

    /// Waiting on you first, then working, then the rest, each keeping the order the Mac sent.
    public var ordered: [RemoteSession] {
        sessions.enumerated()
            .sorted { lhs, rhs in
                let (l, r) = (Self.rank(lhs.element.state), Self.rank(rhs.element.state))
                return l == r ? lhs.offset < rhs.offset : l < r
            }
            .map(\.element)
    }

    /// `ordered`, split into Work, Reviews and Awaiting author in that order, leaving out an empty group.
    public var grouped: [(group: RemoteSessionGroup, sessions: [RemoteSession])] {
        let ordered = ordered
        return RemoteSessionGroup.allCases.compactMap { group in
            let members = ordered.filter { $0.group == group }
            return members.isEmpty ? nil : (group, members)
        }
    }

    /// `grouped`, keeping only the groups listed under `tab`.
    public func grouped(in tab: RemoteSessionTab) -> [(group: RemoteSessionGroup, sessions: [RemoteSession])] {
        grouped.filter { tab.groups.contains($0.group) }
    }

    /// The tabs with at least one session, in order. Reviews asked of you are under Reviews.
    public var tabs: [RemoteSessionTab] {
        RemoteSessionTab.allCases.filter { tab in
            sessions.contains { tab.groups.contains($0.group) } || (tab == .reviews && !reviewRequests.isEmpty)
        }
    }

    /// Nothing to show: no sessions and no reviews asked of you.
    public var isEmpty: Bool { sessions.isEmpty && reviewRequests.isEmpty }

    /// The sessions under `tab` that are waiting on you.
    public func needsYou(in tab: RemoteSessionTab) -> [RemoteSession] {
        needsYou.filter { tab.groups.contains($0.group) }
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

/// The phone's tabs of sessions. Awaiting author is a kind of review, so it shares the Reviews tab.
public enum RemoteSessionTab: String, CaseIterable, Sendable {
    case work
    case reviews

    public var groups: [RemoteSessionGroup] {
        switch self {
        case .work: [.work]
        case .reviews: [.review, .awaitingAuthor]
        }
    }
}

/// When the app asks for Face ID or the passcode again: at launch, and after it has been
/// in the background for `grace`.
public struct AppLockPolicy: Sendable {
    public var grace: TimeInterval

    public init(grace: TimeInterval = 60) {
        self.grace = grace
    }

    /// Whether to lock on coming back to the foreground. Never having left means no.
    public func shouldLock(backgroundedAt: Date?, now: Date) -> Bool {
        guard let backgroundedAt else { return false }
        return now.timeIntervalSince(backgroundedAt) >= grace
    }
}

extension RemoteRefusal {
    /// What to tell the person when the Mac declined something.
    public var explanation: String {
        switch self {
        case .promptGone: "That prompt has already been answered. It's been refreshed."
        case .notRunning: "Claude isn't running in that session."
        case .autoUnavailable: "Unattended isn't available in this session's Claude Code."
        case .unknownSession: "That session no longer exists."
        case .tooLarge: "That's too long to send."
        case .invalid: "The Mac couldn't use that."
        case .rateLimited: "Too many requests. Wait a moment."
        case .busy: "Answer the prompt first, then change the mode."
        case .modeNotChanged: "Claude didn't change mode. The Mac has the details."
        case .reviewChanged: "The review changed since you looked: a commit was pushed, a comment already says one of its findings, or a finding was dismissed. Check it again, then post."
        case .notAReview: "That session isn't a pull request review."
        case .reviewNotReady: "The review isn't finished yet."
        case .ownPullRequest: "It's your own pull request, so GitHub only takes a comment."
        case .posting: "This review is already being posted."
        case .alreadyPosted: "You've already posted this review to GitHub."
        case .cannotFinish: "That session can't be finished that way now: it was finished on the Mac, a pull request reopened, or it's been active again. It's been refreshed."
        case .finishing: "This session is already being finished."
        case .notRequested: "Your review isn't asked for on that pull request any more, or the request was dismissed on the Mac."
        case .noProject: "No project on the Mac covers that repository, so the session has nowhere to run. Set one up in the org's Settings on the Mac."
        case .notYourIssue: "That issue isn't open and assigned to you any more, or the Mac no longer has its org's issues."
        case .reviewBusy: "Claude is busy with this review, or waiting on a prompt. Try again once it's your turn."
        }
    }
}
