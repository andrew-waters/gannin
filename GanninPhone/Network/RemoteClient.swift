import Foundation
import GanninRemote
import Network
import Observation
import UIKit

/// One connection to one paired Mac: finds it, connects, subscribes, keeps what it sends
/// in `state`, reconnects when it drops, and carries the person's intents to it.
@MainActor
@Observable
final class RemoteClient {
    enum Phase: Equatable {
        case idle
        case connecting
        case connected
        case offline(String)
    }

    /// Silence this long means the Mac has gone, whatever TCP says (it heartbeats every 15 seconds).
    static let silenceSeconds: TimeInterval = 40
    static let answerSeconds = 15
    /// Posting a review or previewing it reads the PR from GitHub first (its files, comments
    /// and reviews), which can take far longer than answering a prompt. Giving up too soon
    /// would invite a second tap while the first post is still going.
    static let gitHubSeconds = 120
    /// Finishing a session removes its worktrees, over ssh for one on a server, and finishing a
    /// review removes its checkout. Given up on early, a finish that did land reads as failed.
    static let finishSeconds = 120

    let mac: PairedMac
    private(set) var phase: Phase = .idle
    private(set) var state = RemoteSessionsState()

    @ObservationIgnored private let security: any ClientTransportSecurity
    @ObservationIgnored private let endpoint: @MainActor () -> NWEndpoint?
    @ObservationIgnored private var connection: NWConnection?
    @ObservationIgnored private var decoder = FrameDecoder()
    @ObservationIgnored private var waiting: [String: CheckedContinuation<RemoteResult, Error>] = [:]
    @ObservationIgnored private var waitingPreviews: [String: CheckedContinuation<RemoteReviewPreviewResult, Error>] = [:]
    @ObservationIgnored private var waitingMessages: [String: CheckedContinuation<(text: String?, cut: Bool), Error>] = [:]
    /// Reviews and sessions on issues being started, by request ID.
    @ObservationIgnored private var waitingStarts: [String: CheckedContinuation<RemoteStartResult, Error>] = [:]
    @ObservationIgnored private var closeSignal: CheckedContinuation<Void, Never>?
    @ObservationIgnored private var loop: Task<Void, Never>?
    @ObservationIgnored private var watchdog: Task<Void, Never>?
    @ObservationIgnored private var lastHeard = Date()
    @ObservationIgnored private var attempts = 0
    /// Held while the app is in the background, so the connection lasts as long as iOS allows.
    @ObservationIgnored private var backgroundTask: UIBackgroundTaskIdentifier = .invalid
    /// Set when the connection was closed because iOS was about to suspend the app.
    @ObservationIgnored private var pausedInBackground = false

    init(mac: PairedMac, security: any ClientTransportSecurity, endpoint: @escaping @MainActor () -> NWEndpoint?) {
        self.mac = mac
        self.security = security
        self.endpoint = endpoint
    }

    func start() {
        guard loop == nil else { return }
        loop = Task { [self] in await run() }
        watchdog = Task { [self] in await watchSilence() }
    }

    func stop() {
        loop?.cancel()
        loop = nil
        watchdog?.cancel()
        watchdog = nil
        connection?.cancel()
        connection = nil
        // The cancelled connection's own callback is ignored once it isn't the current one.
        closeSignal?.resume()
        closeSignal = nil
        failWaiting()
        phase = .idle
    }

    /// Keeps the connection open after the app leaves the screen, for as long as iOS gives a
    /// background task, then closes it before the app is suspended. Closing it then tells the Mac
    /// the phone has gone, rather than leaving it a connection that no longer answers.
    func wentToBackground() {
        guard backgroundTask == .invalid else { return }
        // Holds the client strongly: a task left unended when iOS's time runs out gets the app killed,
        // and the closure is let go once it has run.
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "Stay connected to \(mac.name)") { [self] in
            MainActor.assumeIsolated {
                if self.loop != nil {
                    self.stop()
                    self.pausedInBackground = true
                }
                self.endBackgroundTask()
            }
        }
    }

    /// Back on screen: reconnects at once if the connection was closed in the background or
    /// dropped while there, instead of waiting out the retry delay.
    func becameActive() {
        endBackgroundTask()
        if pausedInBackground {
            pausedInBackground = false
            attempts = 0
            start()
        } else if loop != nil, case .offline = phase {
            stop()
            attempts = 0
            start()
        }
    }

    private func endBackgroundTask() {
        guard backgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }

    /// Carries an intent to the Mac and returns what it said. Throws when there's no
    /// connection or the Mac doesn't answer.
    func perform(_ intent: RemoteIntent, session: String, promptID: String? = nil) async throws -> RemoteResult {
        guard phase == .connected else { throw PhoneError.notConnected }
        let id = UUID().uuidString
        let seconds = switch intent {
        // Review Again reads the learnings covering the PR's files from GitHub first.
        case .postReview, .reviewAgain: Self.gitHubSeconds
        case .finish: Self.finishSeconds
        default: Self.answerSeconds
        }
        return try await withCheckedThrowingContinuation { continuation in
            waiting[id] = continuation
            send(.intent(id: id, session: session, promptID: promptID, intent: intent))
            Task { [self] in
                try? await Task.sleep(for: .seconds(seconds))
                waiting.removeValue(forKey: id)?.resume(throwing: PhoneError.timedOut)
            }
        }
    }

    /// Asks the Mac for the whole of the session's last reply, which sessions carry only the start of.
    func fullMessage(session: String) async throws -> (text: String?, cut: Bool) {
        guard phase == .connected else { throw PhoneError.notConnected }
        let id = UUID().uuidString
        return try await withCheckedThrowingContinuation { continuation in
            waitingMessages[id] = continuation
            send(.fullMessage(id: id, session: session))
            Task { [self] in
                try? await Task.sleep(for: .seconds(Self.answerSeconds))
                waitingMessages.removeValue(forKey: id)?.resume(throwing: PhoneError.timedOut)
            }
        }
    }

    /// Asks the Mac what posting the session's review would send. `fresh` has it read the PR
    /// from GitHub again; otherwise it rebuilds from its last read.
    func reviewPreview(session: String, fresh: Bool) async throws -> RemoteReviewPreviewResult {
        guard phase == .connected else { throw PhoneError.notConnected }
        let id = UUID().uuidString
        return try await withCheckedThrowingContinuation { continuation in
            waitingPreviews[id] = continuation
            send(.reviewPreview(id: id, session: session, fresh: fresh))
            Task { [self] in
                try? await Task.sleep(for: .seconds(Self.gitHubSeconds))
                waitingPreviews.removeValue(forKey: id)?.resume(throwing: PhoneError.timedOut)
            }
        }
    }

    /// Asks the Mac to start Claude's review of a pull request your review is asked on. Starting
    /// reads the PR's files from GitHub first, so it's given as long as posting.
    func startReview(pullRequest: String) async throws -> RemoteStartResult {
        try await start { id in .startReview(id: id, pullRequest: pullRequest) }
    }

    /// Asks the Mac to start Work on This or Plan This on one of your issues. `record` answers
    /// whether to record the session in its project, when the issue says the Mac would ask.
    /// Recording commits to GitHub first, so it's given as long as posting.
    func startIssue(_ issue: String, as start: RemoteIssueStart, record: Bool) async throws -> RemoteStartResult {
        try await self.start { id in .startIssue(id: id, issue: issue, start: start, record: record) }
    }

    private func start(_ message: (String) -> ClientMessage) async throws -> RemoteStartResult {
        guard phase == .connected else { throw PhoneError.notConnected }
        let id = UUID().uuidString
        return try await withCheckedThrowingContinuation { continuation in
            waitingStarts[id] = continuation
            send(message(id))
            Task { [self] in
                try? await Task.sleep(for: .seconds(Self.gitHubSeconds))
                waitingStarts.removeValue(forKey: id)?.resume(throwing: PhoneError.timedOut)
            }
        }
    }

    // MARK: Connecting

    private func run() async {
        while !Task.isCancelled {
            if let endpoint = endpoint() {
                await connect(to: endpoint)
                guard !Task.isCancelled else { return }
                attempts += 1
                try? await Task.sleep(for: .seconds(min(30, 1 << min(attempts, 5))))
            } else {
                phase = .offline("Can't find \(mac.name) on this network. To reach it over a VPN, swipe it in the list of Macs and give it an address.")
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }

    /// Returns when the connection has ended.
    private func connect(to endpoint: NWEndpoint) async {
        phase = .connecting
        let parameters: NWParameters
        do {
            parameters = try security.parameters(forMac: mac)
        } catch {
            phase = .offline(error.localizedDescription)
            return
        }
        let connection = NWConnection(to: endpoint, using: parameters)
        self.connection = connection
        decoder = FrameDecoder()
        lastHeard = Date()
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            closeSignal = done
            connection.stateUpdateHandler = { [weak self] newState in
                Task { @MainActor in
                    guard let self, self.connection === connection else { return }
                    switch newState {
                    case .ready:
                        self.send(.hello(name: UIDevice.current.name))
                        self.send(.subscribe)
                        self.receive(on: connection)
                    case .waiting(.tls):
                        // The pinned key refused what this Mac presented: it isn't the Mac that was paired, or
                        // it has a new key. Network.framework reports that as `.waiting` and would keep
                        // retrying the same refusal, leaving the screen on "Connecting". Other waiting
                        // errors (no route, nothing listening) are left to recover when the network does.
                        self.phase = .offline("This isn't the Mac you paired with. Pair \(self.mac.name) again.")
                        connection.cancel()
                    case .failed(let error):
                        self.phase = .offline(error.localizedDescription)
                        connection.cancel()
                    case .cancelled:
                        self.ended()
                    default:
                        break
                    }
                }
            }
            connection.start(queue: .main)
        }
    }

    private func ended() {
        failWaiting()
        if case .offline = phase {} else if loop != nil { phase = .offline("Disconnected from \(mac.name).") }
        let signal = closeSignal
        closeSignal = nil
        connection = nil
        signal?.resume()
    }

    private func receive(on connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { [weak self] data, _, isComplete, error in
            Task { @MainActor in
                guard let self, self.connection === connection else { return }
                if let data, !data.isEmpty { self.handle(data) }
                if isComplete || error != nil {
                    connection.cancel()
                } else {
                    self.receive(on: connection)
                }
            }
        }
    }

    private func handle(_ data: Data) {
        lastHeard = Date()
        decoder.append(data)
        do {
            while let payload = try decoder.next() {
                let message = try FrameCodec.decode(payload, as: ServerMessage.self)
                state.apply(message)
                switch message {
                case .hello:
                    phase = .connected
                    attempts = 0
                case .result(let id, let result):
                    waiting.removeValue(forKey: id)?.resume(returning: result)
                case .reviewPreview(let id, let result):
                    waitingPreviews.removeValue(forKey: id)?.resume(returning: result)
                case .fullMessage(let id, let text, let cut):
                    waitingMessages.removeValue(forKey: id)?.resume(returning: (text, cut))
                case .reviewStarted(let id, let result), .issueStarted(let id, let result):
                    waitingStarts.removeValue(forKey: id)?.resume(returning: result)
                default:
                    break
                }
            }
        } catch FrameError.unsupportedVersion {
            phase = .offline("\(mac.name) runs a different version of Gannin. Update the app on whichever is older.")
            connection?.cancel()
        } catch {
            phase = .offline("Couldn't understand \(mac.name).")
            connection?.cancel()
        }
    }

    private func send(_ message: ClientMessage) {
        guard let connection, let data = try? FrameCodec.encode(message) else { return }
        connection.send(content: data, completion: .contentProcessed { _ in })
    }

    private func failWaiting() {
        let pending = waiting
        waiting = [:]
        for continuation in pending.values { continuation.resume(throwing: PhoneError.notConnected) }
        let previews = waitingPreviews
        waitingPreviews = [:]
        for continuation in previews.values { continuation.resume(throwing: PhoneError.notConnected) }
        let messages = waitingMessages
        waitingMessages = [:]
        for continuation in messages.values { continuation.resume(throwing: PhoneError.notConnected) }
        let starts = waitingStarts
        waitingStarts = [:]
        for continuation in starts.values { continuation.resume(throwing: PhoneError.notConnected) }
    }

    private func watchSilence() async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(5))
            if phase == .connected, Date().timeIntervalSince(lastHeard) > Self.silenceSeconds {
                phase = .offline("\(mac.name) stopped answering.")
                connection?.cancel()
            }
        }
    }
}
