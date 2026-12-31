import Foundation
import GanninRemote

/// Somewhere bytes go to a phone and are closed: a network connection, or a fake in tests.
@MainActor
protocol RemoteLink: AnyObject {
    func send(_ data: Data)
    func close()
}

/// One phone's session with this Mac, over a link that has already authenticated it.
/// It frames what arrives, checks the phone is still paired on every message, sends the
/// sessions and what changes in them, and hands intents to `RemoteIntentHandler`.
@MainActor
final class RemoteConnection {
    let phone: RemotePhone
    private let fingerprint: Data
    private let link: any RemoteLink
    private let handler: RemoteIntentHandler
    private let phones: PairedPhones
    private let macName: String
    private let snapshot: @MainActor () -> [RemoteSession]
    private let requests: @MainActor () -> [RemoteReviewRequest]
    private let startReview: @MainActor (String) async -> RemoteStartResult
    private let ownPullRequests: @MainActor () -> [RemoteOwnPullRequest]
    private let ownIssues: @MainActor () -> [RemoteOwnIssue]
    private let startIssue: @MainActor (String, RemoteIssueStart, Bool) async -> RemoteStartResult
    private var decoder = FrameDecoder()
    private var limiter: IntentRateLimiter
    private var subscribed = false
    private var sent: [RemoteSession] = []
    private var sentRequests: [RemoteReviewRequest] = []
    private var sentPullRequests: [RemoteOwnPullRequest] = []
    private var sentIssues: [RemoteOwnIssue] = []
    private(set) var isClosed = false
    var onClose: ((RemoteConnection) -> Void)?

    init(
        phone: RemotePhone,
        fingerprint: Data,
        link: any RemoteLink,
        handler: RemoteIntentHandler,
        phones: PairedPhones,
        macName: String,
        limiter: IntentRateLimiter = IntentRateLimiter(),
        snapshot: @escaping @MainActor () -> [RemoteSession],
        requests: @escaping @MainActor () -> [RemoteReviewRequest] = { [] },
        startReview: @escaping @MainActor (String) async -> RemoteStartResult = { _ in .refused(reason: .notRequested) },
        ownPullRequests: @escaping @MainActor () -> [RemoteOwnPullRequest] = { [] },
        ownIssues: @escaping @MainActor () -> [RemoteOwnIssue] = { [] },
        startIssue: @escaping @MainActor (String, RemoteIssueStart, Bool) async -> RemoteStartResult = { _, _, _ in .refused(reason: .notYourIssue) }
    ) {
        self.phone = phone
        self.fingerprint = fingerprint
        self.link = link
        self.handler = handler
        self.phones = phones
        self.macName = macName
        self.limiter = limiter
        self.snapshot = snapshot
        self.requests = requests
        self.startReview = startReview
        self.ownPullRequests = ownPullRequests
        self.ownIssues = ownIssues
        self.startIssue = startIssue
    }

    func start() {
        send(.hello(macName: macName))
    }

    func receive(_ data: Data) {
        guard !isClosed else { return }
        // Revoking a phone takes effect on its next message, whatever else closes it.
        guard phones.isPaired(fingerprint) else { return close() }
        decoder.append(data)
        do {
            while let payload = try decoder.next() {
                dispatch(try FrameCodec.decode(payload, as: ClientMessage.self))
            }
        } catch {
            close()
        }
    }

    /// Sends what differs from the last thing this phone was sent.
    func push(_ sessions: [RemoteSession]) {
        guard subscribed, !isClosed else { return }
        let sessions = RemoteSnapshot.fitting(sessions)
        let diff = RemoteSessionDiff.between(old: sent, new: sessions)
        for session in diff.changed { send(.sessionChanged(session: session)) }
        for id in diff.removed { send(.sessionRemoved(id: id)) }
        if !isClosed { sent = sessions }
    }

    /// Sends the reviews asked of you, whole, if they differ from what this phone was last sent.
    func push(requests: [RemoteReviewRequest]) {
        guard subscribed, !isClosed, requests != sentRequests else { return }
        send(.reviewRequests(requests: requests))
        if !isClosed { sentRequests = requests }
    }

    /// Sends your pull requests, whole, if they differ from what this phone was last sent.
    func push(pullRequests: [RemoteOwnPullRequest]) {
        guard subscribed, !isClosed, pullRequests != sentPullRequests else { return }
        send(.ownPullRequests(pullRequests: pullRequests))
        if !isClosed { sentPullRequests = pullRequests }
    }

    /// Sends your issues, whole, if they differ from what this phone was last sent.
    func push(issues: [RemoteOwnIssue]) {
        guard subscribed, !isClosed, issues != sentIssues else { return }
        send(.ownIssues(issues: issues))
        if !isClosed { sentIssues = issues }
    }

    func heartbeat() {
        guard !isClosed else { return }
        send(.heartbeat)
    }

    func close() {
        guard !isClosed else { return }
        isClosed = true
        link.close()
        onClose?(self)
    }

    /// The link ended on its own.
    func linkClosed() {
        guard !isClosed else { return }
        isClosed = true
        onClose?(self)
    }

    private func dispatch(_ message: ClientMessage) {
        switch message {
        case .hello:
            phones.noteSeen(fingerprint)
        case .subscribe:
            subscribed = true
            let sessions = RemoteSnapshot.fitting(snapshot())
            send(.snapshot(sessions: sessions))
            if !isClosed { sent = sessions }
            // Always, even empty: a phone reconnecting still holds the list from before.
            let asked = requests()
            send(.reviewRequests(requests: asked))
            if !isClosed { sentRequests = asked }
            let yours = ownPullRequests()
            send(.ownPullRequests(pullRequests: yours))
            if !isClosed { sentPullRequests = yours }
            let assigned = ownIssues()
            send(.ownIssues(issues: assigned))
            if !isClosed { sentIssues = assigned }
        case .pairRequest, .pairProof:
            // Pairing is for an unpaired connection; a paired phone has no reason to send it.
            close()
        case .intent(let id, let session, let promptID, let intent):
            guard limiter.allow() else {
                send(.result(id: id, result: .refused(reason: .rateLimited)))
                return
            }
            Task { [handler] in
                guard !self.isClosed else { return }
                guard self.phones.isPaired(self.fingerprint) else { return self.close() }
                let result = await handler.handle(session: session, promptID: promptID, intent: intent)
                self.send(.result(id: id, result: result))
            }
        case .fullMessage(let id, let session):
            // Up to a whole frame each, so it counts against the limit as an intent does. Over
            // the limit the phone gets nothing, and says so.
            let reply = limiter.allow() ? handler.fullMessage(session: session) : (text: nil, cut: false)
            send(.fullMessage(id: id, text: reply.text, cut: reply.cut))
        case .reviewPreview(let id, let session, let fresh):
            // A fresh preview reads the PR from GitHub, so it counts against the limit as an intent does.
            guard limiter.allow() else {
                send(.reviewPreview(id: id, result: .refused(reason: .rateLimited)))
                return
            }
            Task { [handler] in
                guard !self.isClosed else { return }
                guard self.phones.isPaired(self.fingerprint) else { return self.close() }
                let result = await handler.preview(session: session, fresh: fresh)
                self.send(.reviewPreview(id: id, result: result))
            }
        case .startReview(let id, let pullRequest):
            // Starts a Claude Code session and reads the PR from GitHub, so it counts against the limit.
            guard limiter.allow() else {
                send(.reviewStarted(id: id, result: .refused(reason: .rateLimited)))
                return
            }
            Task { [startReview] in
                guard !self.isClosed else { return }
                guard self.phones.isPaired(self.fingerprint) else { return self.close() }
                let result = await startReview(pullRequest)
                self.send(.reviewStarted(id: id, result: result))
            }
        case .startIssue(let id, let issue, let start, let record):
            // Starts a Claude Code session and may commit to the harness, so it counts against the limit.
            guard limiter.allow() else {
                send(.issueStarted(id: id, result: .refused(reason: .rateLimited)))
                return
            }
            Task { [startIssue] in
                guard !self.isClosed else { return }
                guard self.phones.isPaired(self.fingerprint) else { return self.close() }
                let result = await startIssue(issue, start, record)
                self.send(.issueStarted(id: id, result: result))
            }
        }
    }

    private func send(_ message: ServerMessage) {
        guard !isClosed else { return }
        do {
            link.send(try FrameCodec.encode(message))
        } catch {
            close()
        }
    }
}
