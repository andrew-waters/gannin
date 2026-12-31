import Foundation

/// What the Mac and the phone agree on before they say anything else.
public enum RemoteProtocol {
    /// Bumped when a message changes in a way an older side can't read.
    public static let version = 7
    /// The Bonjour service the Mac advertises.
    public static let serviceType = "_gannin._tcp"
    /// The largest frame either side accepts, length prefix excluded.
    public static let maxFrameBytes = 256 * 1024
    /// The longest prompt a phone may send a session.
    public static let maxPromptBytes = 8 * 1024
    /// The longest command a permission prompt carries to the phone.
    public static let maxCommandBytes = 4 * 1024
}

/// What a session's claude is doing, as the Mac's `SessionState` says it.
public enum RemoteSessionState: String, Codable, Sendable, Equatable {
    case starting
    case working
    case needsYou = "needs-you"
    case idle
    case exited
    case stopped
}

/// A session's mode. Only Attended and Unattended can be set from the phone;
/// any other mode claude is in is shown by its name in `RemoteSession.modeLabel`.
public enum RemoteMode: String, Codable, Sendable, Equatable {
    case attended
    case unattended
    case other
}

public struct RemoteOption: Codable, Sendable, Equatable {
    public var label: String
    public var description: String

    public init(label: String, description: String) {
        self.label = label
        self.description = description
    }
}

/// One question of an AskUserQuestion.
public struct RemoteQuestionItem: Codable, Sendable, Equatable {
    public var header: String
    public var question: String
    public var options: [RemoteOption]
    public var multiSelect: Bool

    public init(header: String, question: String, options: [RemoteOption], multiSelect: Bool) {
        self.header = header
        self.question = question
        self.options = options
        self.multiSelect = multiSelect
    }
}

/// One of a permission prompt's own numbered choices.
public struct RemoteChoice: Codable, Sendable, Equatable {
    public var number: Int
    public var label: String

    public init(number: Int, label: String) {
        self.number = number
        self.label = label
    }
}

/// What claude is waiting on. `id` names the prompt, so a decision can say which one it answers.
public enum RemotePrompt: Codable, Sendable, Equatable {
    case question(id: String, items: [RemoteQuestionItem])
    /// `choices` is empty until the Mac has read them off the terminal; the phone shows
    /// "Waiting for the prompt" rather than offering a bare Allow.
    case permission(id: String, tool: String, command: String, commandTruncated: Bool, choices: [RemoteChoice])

    public var id: String {
        switch self {
        case .question(let id, _): id
        case .permission(let id, _, _, _, _): id
        }
    }

    /// Cuts `command` to `maxCommandBytes` of UTF-8 at a character boundary.
    public static func truncated(_ command: String) -> (text: String, wasCut: Bool) {
        guard command.utf8.count > RemoteProtocol.maxCommandBytes else { return (command, false) }
        var text = ""
        var bytes = 0
        for character in command {
            let size = character.utf8.count
            if bytes + size > RemoteProtocol.maxCommandBytes { break }
            text.append(character)
            bytes += size
        }
        return (text, true)
    }
}

/// Which section a session is listed under, as the Mac's session grid groups them.
public enum RemoteSessionGroup: String, Codable, Sendable, Equatable, CaseIterable {
    /// Everything that isn't a PR review: coding, plans, asks, routines.
    case work
    /// A PR review, and its helpers, with a result still to post or still running.
    case review
    /// A PR review whose latest result is on GitHub: nothing is left for the reviewer to post.
    case awaitingAuthor = "awaiting-author"
}

/// A pull request a session opened, or the one a review is of, as the Mac last read it from GitHub.
public struct RemotePullRequest: Codable, Sendable, Equatable, Identifiable {
    public enum State: String, Codable, Sendable, Equatable {
        case open, draft, merged, closed
    }

    /// GitHub's review decision. `approved` only while the approval stands: the Mac drops it
    /// once the approver has been asked to review again.
    public enum Decision: String, Codable, Sendable, Equatable {
        case approved
        case changesRequested = "changes-requested"
        case reviewRequired = "review-required"
    }

    /// The most a session sends: a session's branch rarely has more.
    public static let maxPerSession = 5

    public var id: String
    /// `owner/repo#123`.
    public var reference: String
    public var title: String
    public var url: String
    public var state: State
    public var decision: Decision?
    /// It conflicts with its base branch.
    public var conflicting: Bool
    public var checksFailed: Int
    public var checksPending: Int
    public var checksPassed: Int

    public init(
        id: String, reference: String, title: String, url: String, state: State, decision: Decision?,
        conflicting: Bool, checksFailed: Int, checksPending: Int, checksPassed: Int
    ) {
        self.id = id
        self.reference = reference
        self.title = title
        self.url = url
        self.state = state
        self.decision = decision
        self.conflicting = conflicting
        self.checksFailed = checksFailed
        self.checksPending = checksPending
        self.checksPassed = checksPassed
    }
}

/// How a session can be finished now, as the Mac offers it.
public enum RemoteFinish: String, Codable, Sendable, Equatable {
    /// Every pull request is merged or closed: Finish and Clean Up ends it and its helpers,
    /// removes its worktrees and forgets it.
    case merged
    /// Nothing has happened in it for three days: Finish and Clean Up, as for `merged`.
    case stale
    /// A PR review: its reviewer is ended and the review kept in the history.
    case review
    /// A planning session: End Plan stops claude and keeps the plan.
    case plan
}

/// The kind of review GitHub is sent.
public enum RemoteReviewEvent: String, Codable, Sendable, Equatable, CaseIterable {
    case comment
    case approve
    case requestChanges = "request-changes"
}

/// A review's own result, and whether it has gone to GitHub.
public struct RemoteReviewSummary: Codable, Sendable, Equatable {
    /// What Claude would do: approve, comment or request changes. Nil when it gave no verdict.
    public var verdict: RemoteReviewEvent?
    public var headline: String?
    /// `low`, `medium` or `high`.
    public var risk: String?
    /// 1 to 5.
    public var effort: Int?
    public var findings: Int
    /// What was posted, nil until it has been.
    public var posted: RemoteReviewEvent?
    public var postedAt: Date?
    /// Whether what was posted is this result, not an earlier round's.
    public var postedLatest: Bool
    /// Whether the phone may offer Post: the result is final (a workflow run has finished).
    public var canPost: Bool
    /// Whether the phone may offer Review Again: Claude is waiting for a prompt, or not running
    /// (the Mac resumes it). Not while it works or a prompt of its own waits.
    public var canReviewAgain: Bool

    public init(
        verdict: RemoteReviewEvent?, headline: String?, risk: String?, effort: Int?, findings: Int,
        posted: RemoteReviewEvent?, postedAt: Date?, postedLatest: Bool, canPost: Bool, canReviewAgain: Bool = false
    ) {
        self.verdict = verdict
        self.headline = headline
        self.risk = risk
        self.effort = effort
        self.findings = findings
        self.posted = posted
        self.postedAt = postedAt
        self.postedLatest = postedLatest
        self.canPost = canPost
        self.canReviewAgain = canReviewAgain
    }
}

/// A session as the phone sees it.
public struct RemoteSession: Codable, Sendable, Equatable, Identifiable {
    public var id: String
    /// `owner/repo#123` or the like, as the Mac's tabs show it.
    public var reference: String
    public var title: String
    /// Plan, Review, Code, Ask and so on: for showing, not for deciding anything.
    public var kind: String
    public var group: RemoteSessionGroup
    public var state: RemoteSessionState
    public var mode: RemoteMode
    public var modeLabel: String
    /// False once the Mac has found auto mode unavailable on this session's box.
    public var canGoUnattended: Bool
    public var prompt: RemotePrompt?
    /// The start of Claude's last reply. The whole of it is asked for with `ClientMessage.fullMessage`.
    public var lastMessage: String?
    /// Whether `lastMessage` is only the start of the reply.
    public var lastMessageCut: Bool
    /// The session's pull requests, or the one a review is of; at most `RemotePullRequest.maxPerSession`.
    public var pullRequests: [RemotePullRequest]
    /// For a PR review with a result.
    public var review: RemoteReviewSummary?
    /// How it can be finished now; nil when it can't be.
    public var finish: RemoteFinish?

    public init(
        id: String,
        reference: String,
        title: String,
        kind: String,
        group: RemoteSessionGroup = .work,
        state: RemoteSessionState,
        mode: RemoteMode,
        modeLabel: String,
        canGoUnattended: Bool,
        prompt: RemotePrompt? = nil,
        lastMessage: String? = nil,
        lastMessageCut: Bool = false,
        pullRequests: [RemotePullRequest] = [],
        review: RemoteReviewSummary? = nil,
        finish: RemoteFinish? = nil
    ) {
        self.id = id
        self.reference = reference
        self.title = title
        self.kind = kind
        self.group = group
        self.state = state
        self.mode = mode
        self.modeLabel = modeLabel
        self.canGoUnattended = canGoUnattended
        self.prompt = prompt
        self.lastMessage = lastMessage
        self.lastMessageCut = lastMessageCut
        self.pullRequests = pullRequests
        self.review = review
        self.finish = finish
    }
}

/// One of a review's findings, and where posting would put it.
public struct RemoteFinding: Codable, Sendable, Equatable, Identifiable {
    public enum Placement: String, Codable, Sendable, Equatable {
        /// An inline comment on its line.
        case inline
        /// Its line isn't in the diff, so it goes in the review's body.
        case body
        /// The PR already says much the same, so it isn't posted.
        case leftOut = "left-out"
        /// Dismissed by the reviewer, on the Mac or the phone.
        case dismissed
    }

    /// The Mac's key for the finding (`Finding.key`), which dismissing names.
    public var key: String
    public var path: String
    public var line: Int?
    /// `blocker`, `major`, `minor` or `nit`.
    public var severity: String?
    public var comment: String
    public var placement: Placement
    /// For one left out: who already said it.
    public var saidBy: String?

    public var id: String { key }

    public init(key: String, path: String, line: Int?, severity: String?, comment: String, placement: Placement, saidBy: String? = nil) {
        self.key = key
        self.path = path
        self.line = line
        self.severity = severity
        self.comment = comment
        self.placement = placement
        self.saidBy = saidBy
    }
}

/// A review thread of the viewer's that posting resolves.
public struct RemoteThread: Codable, Sendable, Equatable {
    public var path: String
    public var line: Int?
    public var body: String

    public init(path: String, line: Int?, body: String) {
        self.path = path
        self.line = line
        self.body = body
    }
}

/// What posting a review would send to GitHub now, built by the Mac from a fresh read of the PR.
public struct RemoteReviewPreview: Codable, Sendable, Equatable {
    public static let maxFindings = 100
    public static let maxComment = 1000
    public static let maxSummary = 8 * 1024
    public static let maxThreads = 20

    /// Names exactly what would be posted (the comments, the body and the commit). Posting
    /// sends it back, and the Mac refuses with `reviewChanged` if its own differs by then.
    public var revision: String
    /// `owner/repo#123`.
    public var reference: String
    public var summary: String
    /// GitHub takes only a comment on the viewer's own PR.
    public var isOwnPullRequest: Bool
    /// What the Mac's Post Review would pick: Claude's verdict, or Comment when the review
    /// is older than the PR's latest commits or the PR is the viewer's.
    public var suggested: RemoteReviewEvent
    /// Why the review may not match the PR now, if the Mac knows.
    public var outOfDate: String?
    /// The PR's comments couldn't be read, so findings it already has may be posted again.
    public var commentCheckFailed: String?
    public var findings: [RemoteFinding]
    /// Inline comments the reviewer wrote on the Mac, which go too.
    public var ownComments: Int
    public var threads: [RemoteThread]
    /// Findings that didn't fit in one message. The phone doesn't post a review it can't show in full.
    public var findingsNotShown: Int

    public init(
        revision: String, reference: String, summary: String, isOwnPullRequest: Bool, suggested: RemoteReviewEvent,
        outOfDate: String?, commentCheckFailed: String?, findings: [RemoteFinding], ownComments: Int,
        threads: [RemoteThread], findingsNotShown: Int = 0
    ) {
        self.revision = revision
        self.reference = reference
        self.summary = summary
        self.isOwnPullRequest = isOwnPullRequest
        self.suggested = suggested
        self.outOfDate = outOfDate
        self.commentCheckFailed = commentCheckFailed
        self.findings = findings
        self.ownComments = ownComments
        self.threads = threads
        self.findingsNotShown = findingsNotShown
    }

    /// Whether everything that would be posted is in this preview.
    public var isComplete: Bool { findingsNotShown == 0 }

    /// Cut to fit one frame. Text is shortened to the caps; then, while it's still too big,
    /// findings go from the end (dismissed ones are last) and are counted in `findingsNotShown`.
    public func fitted() -> RemoteReviewPreview {
        var preview = self
        preview.summary = String(summary.prefix(Self.maxSummary))
        preview.threads = threads.prefix(Self.maxThreads).map {
            RemoteThread(path: $0.path, line: $0.line, body: String($0.body.prefix(Self.maxComment)))
        }
        let kept = findings.prefix(Self.maxFindings).map { finding in
            var finding = finding
            finding.comment = String(finding.comment.prefix(Self.maxComment))
            return finding
        }
        preview.findings = Array(kept)
        preview.findingsNotShown = findingsNotShown + findings.count - kept.count
        while preview.encodedSize() > RemoteProtocol.maxFrameBytes, !preview.findings.isEmpty {
            preview.findings.removeLast()
            preview.findingsNotShown += 1
        }
        return preview
    }

    private func encodedSize() -> Int {
        let message = ServerMessage.reviewPreview(id: String(repeating: "0", count: 36), result: .ready(preview: self))
        guard let data = try? JSONEncoder().encode(Frame(v: RemoteProtocol.version, m: message)) else { return .max }
        return data.count
    }
}

/// The Mac's answer to a preview request.
public enum RemoteReviewPreviewResult: Codable, Sendable, Equatable {
    case ready(preview: RemoteReviewPreview)
    case refused(reason: RemoteRefusal)
    /// GitHub couldn't be read.
    case failed(message: String)
}

/// A pull request whose review is asked of you, as the Mac's last check of GitHub found it, with no
/// review of it running yet.
public struct RemoteReviewRequest: Codable, Sendable, Equatable, Identifiable {
    /// The most the Mac sends, and fewer when they don't fit one frame (`RemoteList.fitting`).
    public static let maxRequests = 50
    public static let maxTitle = 200

    /// The pull request's node ID, which starting its review names.
    public var id: String
    /// `owner/repo#123`.
    public var reference: String
    public var title: String
    public var url: String
    /// Who opened it.
    public var author: String?
    public var isDraft: Bool
    public var updatedAt: Date
    /// Why the Mac can't run its review (no project covers its repository), nil when it can.
    public var cannotStart: String?

    public init(id: String, reference: String, title: String, url: String, author: String?, isDraft: Bool, updatedAt: Date, cannotStart: String? = nil) {
        self.id = id
        self.reference = reference
        self.title = title
        self.url = url
        self.author = author
        self.isDraft = isDraft
        self.updatedAt = updatedAt
        self.cannotStart = cannotStart
    }
}

/// One of your open pull requests and where it stands, as the Mac's Inbox lists it under Your
/// pull requests.
public struct RemoteOwnPullRequest: Codable, Sendable, Equatable, Identifiable {
    /// The most the Mac sends. With titles and standings cut to `maxText` in characters of up to
    /// four bytes, they fit one frame; `RemoteList.fitting` drops those that don't.
    public static let maxPullRequests = 100
    public static let maxText = 200

    /// How the standing is tinted, as the Inbox tints it.
    public enum Tone: String, Codable, Sendable {
        case quiet, warning, critical, good, info
    }

    /// The head commit's checks, nil when it has none.
    public enum Checks: String, Codable, Sendable {
        case passing, failing, running
    }

    /// The pull request's node ID.
    public var id: String
    /// The org or account whose workload it's in.
    public var org: String
    /// `owner/repo#123`.
    public var reference: String
    public var title: String
    public var url: String
    /// Where it stands, in the Inbox's words ("Changes requested", "Waiting on Sam").
    public var standing: String
    public var tone: Tone
    public var checks: Checks?
    public var updatedAt: Date

    public init(id: String, org: String, reference: String, title: String, url: String, standing: String, tone: Tone, checks: Checks?, updatedAt: Date) {
        self.id = id
        self.org = org
        self.reference = reference
        self.title = title
        self.url = url
        self.standing = standing
        self.tone = tone
        self.checks = checks
        self.updatedAt = updatedAt
    }
}

/// An open issue assigned to you, as the Mac's Inbox lists it under Your issues, with what the
/// phone may start on it.
public struct RemoteOwnIssue: Codable, Sendable, Equatable, Identifiable {
    /// The most the Mac sends. With titles, statuses and reasons cut to `maxText` in characters of
    /// up to four bytes, they fit one frame (100 wouldn't); `RemoteList.fitting` drops those that don't.
    public static let maxIssues = 50
    public static let maxText = 200

    /// The issue's node ID, which starting a session on it names.
    public var id: String
    /// The org or account whose issues it's in.
    public var org: String
    /// `owner/repo#123`.
    public var reference: String
    public var title: String
    public var url: String
    /// Its board status and how long it's had it, in the Inbox's words ("In progress, 3d").
    public var status: String
    public var inProgress: Bool
    /// When its status last changed, else when it was opened.
    public var movedAt: Date
    /// Its Work on This session, when it has one the phone can open.
    public var workSession: String?
    /// Its planning session, when it has one the phone can open.
    public var planSession: String?
    /// Why the Mac can't start a session on it (no project covers its repository), nil when it can.
    public var cannotStart: String?
    /// The project Work on This would run in, when the Mac asks before committing the session's
    /// brief and record there; nil when it records without asking. The phone asks in its place.
    public var asksToRecordIn: String?

    public init(
        id: String, org: String, reference: String, title: String, url: String, status: String, inProgress: Bool, movedAt: Date,
        workSession: String? = nil, planSession: String? = nil, cannotStart: String? = nil, asksToRecordIn: String? = nil
    ) {
        self.id = id
        self.org = org
        self.reference = reference
        self.title = title
        self.url = url
        self.status = status
        self.inProgress = inProgress
        self.movedAt = movedAt
        self.workSession = workSession
        self.planSession = planSession
        self.cannotStart = cannotStart
        self.asksToRecordIn = asksToRecordIn
    }
}

/// What the phone starts on an issue, as the Mac's buttons of the same names do.
public enum RemoteIssueStart: String, Codable, Sendable, Equatable {
    /// Work on This: Claude Code works on the issue.
    case work
    /// Plan This: a planning session about the issue.
    case plan
}

/// The Mac's answer to starting a review, or a session on an issue.
public enum RemoteStartResult: Codable, Sendable, Equatable {
    /// The session: the one just started, or the one the pull request or issue already had.
    case started(session: String)
    case refused(reason: RemoteRefusal)
    case failed(message: String)
}

public struct RemoteAnswer: Codable, Sendable, Equatable {
    public var question: String
    public var answer: String

    public init(question: String, answer: String) {
        self.question = question
        self.answer = answer
    }
}

/// What the phone asks of a session. Never terminal keys: the Mac decides how each reaches claude.
public enum RemoteIntent: Codable, Sendable, Equatable {
    case answer(answers: [RemoteAnswer])
    case choose(number: Int)
    case deny
    case prompt(text: String)
    case interrupt
    case setMode(mode: RemoteMode)
    /// Posts a review's result to GitHub. `revision` is the preview's: the Mac posts only if
    /// what it would post now is still exactly that.
    case postReview(event: RemoteReviewEvent, revision: String)
    /// Dismisses one of a review's findings, or brings it back, as the Mac's review tab does.
    case dismissFinding(key: String, dismissed: Bool)
    /// Finishes the session the way the phone was offered (`RemoteSession.finish`). The Mac
    /// refuses with `cannotFinish` when it would now finish it another way, or not at all.
    case finish(kind: RemoteFinish)
    /// Asks a PR review's Claude to fetch the PR and review it afresh, as Review Again does on the
    /// Mac. Refused with `reviewBusy` while Claude works or a prompt of its own waits.
    case reviewAgain

    /// The reason the Mac would refuse this intent whatever the session's state, if any.
    public var invalidReason: RemoteRefusal? {
        switch self {
        case .prompt(let text):
            if text.utf8.count > RemoteProtocol.maxPromptBytes { return .tooLarge }
            return text.allSatisfy(\.isWhitespace) ? .invalid : nil
        case .answer(let answers):
            return answers.isEmpty ? .invalid : nil
        case .choose(let number):
            return number < 1 ? .invalid : nil
        case .setMode(let mode):
            return mode == .other ? .invalid : nil
        case .postReview(_, let revision):
            return revision.isEmpty ? .invalid : nil
        case .dismissFinding(let key, _):
            return key.isEmpty ? .invalid : nil
        case .deny, .interrupt, .finish, .reviewAgain:
            return nil
        }
    }

    /// Whether the intent answers the session's pending prompt, and so must name it.
    public var answersPrompt: Bool {
        switch self {
        case .answer, .choose, .deny: true
        case .prompt, .interrupt, .setMode, .postReview, .dismissFinding, .finish, .reviewAgain: false
        }
    }
}

public enum RemoteRefusal: String, Codable, Sendable, Equatable, CaseIterable {
    /// The prompt the decision named is no longer the session's.
    case promptGone
    case notRunning
    case autoUnavailable
    case unknownSession
    case tooLarge
    case invalid
    case rateLimited
    /// The session is waiting on a prompt, so its mode can't be switched now.
    case busy
    /// claude didn't land in the mode asked for.
    case modeNotChanged
    /// What posting would send has changed since the preview: a commit was pushed, a comment
    /// already says one of the findings, or a finding was dismissed elsewhere. The phone shows
    /// the new preview.
    case reviewChanged
    /// The session isn't a PR review.
    case notAReview
    /// The review has no result to post yet, or its workflow run is still going.
    case reviewNotReady
    /// GitHub takes only a comment on the viewer's own pull request.
    case ownPullRequest
    /// This review is being posted already.
    case posting
    /// The same review is already on GitHub.
    case alreadyPosted
    /// The session can't be finished the way the phone asked: it was finished on the Mac, its
    /// pull requests reopened, or it has been active again.
    case cannotFinish
    /// The session is being finished already.
    case finishing
    /// The pull request no longer asks for your review, or the request was dismissed on the Mac.
    case notRequested
    /// No project on the Mac covers the pull request's or issue's repository, so its session has
    /// nowhere to run.
    case noProject
    /// The issue isn't one of yours the Mac lists: it was closed or unassigned, or its org's
    /// issues aren't loaded on the Mac.
    case notYourIssue
    /// The review's Claude is working, or waiting on a prompt of its own, so it can't be asked to
    /// review again now.
    case reviewBusy
}

public enum RemoteResult: Codable, Sendable, Equatable {
    case ok
    case refused(reason: RemoteRefusal)
    /// The Mac tried and GitHub didn't take all of it; says what happened.
    case failed(message: String)
}

public enum ClientMessage: Codable, Sendable, Equatable {
    case hello(name: String)
    case subscribe
    /// `promptID` is required when `intent.answersPrompt`.
    case intent(id: String, session: String, promptID: String?, intent: RemoteIntent)
    /// Asks what posting a review would send now; answered by `ServerMessage.reviewPreview` with
    /// the same `id`. `fresh` reads the PR from GitHub again; otherwise the Mac rebuilds the
    /// preview from its last read, as after dismissing a finding.
    case reviewPreview(id: String, session: String, fresh: Bool)
    /// Asks for the whole of a session's last reply; answered by `ServerMessage.fullMessage` with the same `id`.
    case fullMessage(id: String, session: String)
    /// Starts Claude's review of one of `ServerMessage.reviewRequests` (the pull request's ID), as
    /// Review with Claude does on the Mac; answered by `ServerMessage.reviewStarted` with the same `id`.
    case startReview(id: String, pullRequest: String)
    /// Starts Work on This or Plan This on one of `ServerMessage.ownIssues` (the issue's ID);
    /// answered by `ServerMessage.issueStarted` with the same `id`. `record` is the person's
    /// answer to recording the session in its project, asked when `RemoteOwnIssue.asksToRecordIn`
    /// is set; a plan isn't recorded.
    case startIssue(id: String, issue: String, start: RemoteIssueStart, record: Bool)
    /// First message of pairing, the only one an unpaired phone may send. `nonce` is `PairingNonce.byteCount` random bytes.
    case pairRequest(name: String, nonce: Data)
    /// The phone's `PairingProof` (role phone), answering `ServerMessage.pairChallenge`.
    case pairProof(Data)
}

public enum ServerMessage: Codable, Sendable, Equatable {
    case hello(macName: String)
    case snapshot(sessions: [RemoteSession])
    case sessionChanged(session: RemoteSession)
    case sessionRemoved(id: String)
    case result(id: String, result: RemoteResult)
    case reviewPreview(id: String, result: RemoteReviewPreviewResult)
    /// The session's last reply, nil when it has none or is gone. `cut` when even this had to be
    /// shortened to fit one frame (`RemoteFullMessage.fitting`).
    case fullMessage(id: String, text: String?, cut: Bool)
    /// Every review asked of you that has no review running, in full: sent after the snapshot and
    /// again whenever it changes. At most `RemoteReviewRequest.maxRequests`.
    case reviewRequests(requests: [RemoteReviewRequest])
    case reviewStarted(id: String, result: RemoteStartResult)
    /// Your open pull requests, as the Mac's Inbox lists them, in full: sent after the snapshot
    /// and again whenever they change. At most `RemoteOwnPullRequest.maxPullRequests`.
    case ownPullRequests(pullRequests: [RemoteOwnPullRequest])
    /// The open issues assigned to you, as the Mac's Inbox lists them, in full: sent after the
    /// snapshot and again whenever they change. At most `RemoteOwnIssue.maxIssues`.
    case ownIssues(issues: [RemoteOwnIssue])
    case issueStarted(id: String, result: RemoteStartResult)
    case heartbeat
    /// The Mac's nonce, once the pairing secret has been spent on this connection.
    case pairChallenge(nonce: Data)
    /// The phone's proof held and the person confirmed on the Mac; carries the Mac's own `PairingProof`.
    case pairAccepted(proof: Data)
    case pairRejected(reason: PairingRefusal)
}

public enum PairingRefusal: String, Codable, Sendable, Equatable {
    /// The pairing code was used already or its two minutes are up.
    case expired
    /// The phone's proof didn't match: it was given a different code.
    case wrongCode
    /// The person on the Mac said no.
    case declined
    /// A message out of order or the wrong size.
    case invalid
}
