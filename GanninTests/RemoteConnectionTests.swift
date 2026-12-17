import Foundation
import GanninRemote
import Testing
@testable import Gannin

@MainActor
private final class FakeLink: RemoteLink {
    private(set) var frames: [Data] = []
    private(set) var closed = false

    func send(_ data: Data) { frames.append(data) }
    func close() { closed = true }

    /// What the Mac has sent, decoded.
    func messages() throws -> [ServerMessage] {
        var decoder = FrameDecoder()
        frames.forEach { decoder.append($0) }
        var out: [ServerMessage] = []
        while let payload = try decoder.next() { out.append(try FrameCodec.decode(payload, as: ServerMessage.self)) }
        return out
    }
}

private let phoneKey = Data([1, 2, 3, 4])

private func session(_ id: String, state: RemoteSessionState = .working) -> RemoteSession {
    RemoteSession(id: id, reference: "acme/app#1", title: "Fix", kind: "Code", state: state, mode: .attended, modeLabel: "Attended", canGoUnattended: true)
}

@MainActor
private struct Fixture {
    let link = FakeLink()
    let phones: PairedPhones
    let control = FakeControl()
    let connection: RemoteConnection
    let defaults: UserDefaults

    init(
        limit: Int = 20,
        sessions: @escaping @MainActor () -> [RemoteSession] = { [session("A")] },
        requests: @escaping @MainActor () -> [RemoteReviewRequest] = { [] },
        startReview: @escaping @MainActor (String) async -> RemoteStartResult = { _ in .refused(reason: .notRequested) },
        ownPullRequests: @escaping @MainActor () -> [RemoteOwnPullRequest] = { [] },
        ownIssues: @escaping @MainActor () -> [RemoteOwnIssue] = { [] },
        startIssue: @escaping @MainActor (String, RemoteIssueStart, Bool) async -> RemoteStartResult = { _, _, _ in .refused(reason: .notYourIssue) }
    ) {
        defaults = UserDefaults(suiteName: "remote-connection-tests-\(UUID().uuidString)")!
        phones = PairedPhones(defaults: defaults)
        let phone = phones.add(name: "Alex's iPhone", fingerprint: phoneKey)
        connection = RemoteConnection(
            phone: phone, fingerprint: phoneKey, link: link,
            handler: RemoteIntentHandler(control: control), phones: phones, macName: "Studio",
            limiter: IntentRateLimiter(limit: limit, window: 60), snapshot: sessions,
            requests: requests, startReview: startReview, ownPullRequests: ownPullRequests,
            ownIssues: ownIssues, startIssue: startIssue
        )
    }

    func receive(_ message: ClientMessage) throws {
        connection.receive(try FrameCodec.encode(message))
    }

    /// Intents finish in a task of their own.
    func settle() async {
        for _ in 0..<50 { await Task.yield() }
    }
}

@Test @MainActor func aConnectionStartsByNamingTheMac() throws {
    let f = Fixture()
    f.connection.start()
    #expect(try f.link.messages() == [.hello(macName: "Studio")])
}

@Test @MainActor func subscribingSendsEverySession() throws {
    let f = Fixture(sessions: { [session("A"), session("B")] })
    try f.receive(.subscribe)
    #expect(try f.link.messages() == [.snapshot(sessions: [session("A"), session("B")]), .reviewRequests(requests: []), .ownPullRequests(pullRequests: []), .ownIssues(issues: [])])
}

private func request(_ id: String, title: String = "Add search") -> RemoteReviewRequest {
    RemoteReviewRequest(id: id, reference: "acme/app#2", title: title, url: "https://github.com/acme/app/pull/2",
                        author: "sam", isDraft: false, updatedAt: Date(timeIntervalSince1970: 1_800_000_000))
}

@Test @MainActor func reviewsAskedOfYouAreSentWholeAndOnlyWhenTheyChange() throws {
    let f = Fixture(requests: { [request("PR_1")] })
    f.connection.push(requests: [request("PR_1"), request("PR_2")])
    #expect(try f.link.messages().isEmpty)
    try f.receive(.subscribe)
    f.connection.push(requests: [request("PR_1")])
    f.connection.push(requests: [request("PR_1", title: "Add search, take 2")])
    f.connection.push(requests: [])
    #expect(try f.link.messages() == [
        .snapshot(sessions: [session("A")]),
        .reviewRequests(requests: [request("PR_1")]),
        .ownPullRequests(pullRequests: []),
        .ownIssues(issues: []),
        .reviewRequests(requests: [request("PR_1", title: "Add search, take 2")]),
        .reviewRequests(requests: []),
    ])
}

private func ownPullRequest(_ id: String, standing: String = "Waiting on Sam") -> RemoteOwnPullRequest {
    RemoteOwnPullRequest(id: id, org: "acme", reference: "acme/app#3", title: "Add search", url: "https://github.com/acme/app/pull/3",
                         standing: standing, tone: .info, checks: .passing, updatedAt: Date(timeIntervalSince1970: 1_800_000_000))
}

@Test @MainActor func yourPullRequestsAreSentWholeAndOnlyWhenTheyChange() throws {
    let f = Fixture(ownPullRequests: { [ownPullRequest("PR_1")] })
    f.connection.push(pullRequests: [ownPullRequest("PR_2")])
    #expect(try f.link.messages().isEmpty)
    try f.receive(.subscribe)
    f.connection.push(pullRequests: [ownPullRequest("PR_1")])
    f.connection.push(pullRequests: [ownPullRequest("PR_1", standing: "Approved")])
    f.connection.push(pullRequests: [])
    #expect(try f.link.messages() == [
        .snapshot(sessions: [session("A")]),
        .reviewRequests(requests: []),
        .ownPullRequests(pullRequests: [ownPullRequest("PR_1")]),
        .ownIssues(issues: []),
        .ownPullRequests(pullRequests: [ownPullRequest("PR_1", standing: "Approved")]),
        .ownPullRequests(pullRequests: []),
    ])
}

/// The pull requests a connection asked the Mac to start reviews of.
@MainActor
private final class Starts {
    private(set) var asked: [String] = []

    func start(_ id: String) async -> RemoteStartResult {
        asked.append(id)
        return .started(session: "S1")
    }
}

@Test @MainActor func startingAReviewAnswersWithItsSession() async throws {
    let starts = Starts()
    let f = Fixture(startReview: starts.start)
    try f.receive(.startReview(id: "1", pullRequest: "PR_1"))
    await f.settle()
    #expect(starts.asked == ["PR_1"])
    #expect(try f.link.messages() == [.reviewStarted(id: "1", result: .started(session: "S1"))])
}

@Test @MainActor func startingReviewsCountsAgainstTheLimit() async throws {
    let starts = Starts()
    let f = Fixture(limit: 1, startReview: starts.start)
    try f.receive(.startReview(id: "1", pullRequest: "PR_1"))
    try f.receive(.startReview(id: "2", pullRequest: "PR_2"))
    await f.settle()
    #expect(starts.asked == ["PR_1"])
    #expect(try f.link.messages().contains(.reviewStarted(id: "2", result: .refused(reason: .rateLimited))))
}

@Test @MainActor func aRevokedPhoneStartsNoReview() async throws {
    let starts = Starts()
    let f = Fixture(startReview: starts.start)
    try f.receive(.startReview(id: "1", pullRequest: "PR_1"))
    f.phones.revoke(try #require(f.phones.phone(for: phoneKey)))
    await f.settle()
    #expect(starts.asked.isEmpty)
    #expect(f.connection.isClosed)
}

private func ownIssue(_ id: String, status: String = "Open") -> RemoteOwnIssue {
    RemoteOwnIssue(id: id, org: "acme", reference: "acme/app#4", title: "Search is slow", url: "https://github.com/acme/app/issues/4",
                   status: status, inProgress: false, movedAt: Date(timeIntervalSince1970: 1_800_000_000))
}

@Test @MainActor func yourIssuesAreSentWholeAndOnlyWhenTheyChange() throws {
    let f = Fixture(ownIssues: { [ownIssue("I_1")] })
    f.connection.push(issues: [ownIssue("I_2")])
    #expect(try f.link.messages().isEmpty)
    try f.receive(.subscribe)
    f.connection.push(issues: [ownIssue("I_1")])
    f.connection.push(issues: [ownIssue("I_1", status: "In progress")])
    #expect(try f.link.messages() == [
        .snapshot(sessions: [session("A")]),
        .reviewRequests(requests: []),
        .ownPullRequests(pullRequests: []),
        .ownIssues(issues: [ownIssue("I_1")]),
        .ownIssues(issues: [ownIssue("I_1", status: "In progress")]),
    ])
}

/// The issues a connection asked the Mac to start sessions on.
@MainActor
private final class IssueStarts {
    private(set) var asked: [String] = []

    func start(_ id: String, _ start: RemoteIssueStart, _ record: Bool) async -> RemoteStartResult {
        asked.append("\(id) \(start.rawValue) \(record)")
        return .started(session: "S2")
    }
}

@Test @MainActor func startingOnAnIssuePassesWhatThePhoneAskedAndAnswersWithTheSession() async throws {
    let starts = IssueStarts()
    let f = Fixture(startIssue: starts.start)
    try f.receive(.startIssue(id: "1", issue: "I_1", start: .work, record: false))
    await f.settle()
    #expect(starts.asked == ["I_1 work false"])
    #expect(try f.link.messages() == [.issueStarted(id: "1", result: .started(session: "S2"))])
}

@Test @MainActor func startingOnIssuesCountsAgainstTheLimit() async throws {
    let starts = IssueStarts()
    let f = Fixture(limit: 1, startIssue: starts.start)
    try f.receive(.startIssue(id: "1", issue: "I_1", start: .plan, record: false))
    try f.receive(.startIssue(id: "2", issue: "I_2", start: .plan, record: false))
    await f.settle()
    #expect(starts.asked == ["I_1 plan false"])
    #expect(try f.link.messages().contains(.issueStarted(id: "2", result: .refused(reason: .rateLimited))))
}

@Test @MainActor func aRevokedPhoneStartsNothingOnAnIssue() async throws {
    let starts = IssueStarts()
    let f = Fixture(startIssue: starts.start)
    try f.receive(.startIssue(id: "1", issue: "I_1", start: .work, record: true))
    f.phones.revoke(try #require(f.phones.phone(for: phoneKey)))
    await f.settle()
    #expect(starts.asked.isEmpty)
    #expect(f.connection.isClosed)
}

@Test @MainActor func onlyChangesAreSentAfterTheSnapshot() throws {
    let f = Fixture()
    f.connection.push([session("A"), session("B")])
    #expect(try f.link.messages().isEmpty)
    try f.receive(.subscribe)
    f.connection.push([session("A"), session("B", state: .needsYou)])
    f.connection.push([session("A"), session("B", state: .needsYou)])
    f.connection.push([session("B", state: .needsYou)])
    #expect(try f.link.messages() == [
        .snapshot(sessions: [session("A")]),
        .reviewRequests(requests: []),
        .ownPullRequests(pullRequests: []),
        .ownIssues(issues: []),
        .sessionChanged(session: session("B", state: .needsYou)),
        .sessionRemoved(id: "A"),
    ])
}

@Test @MainActor func anIntentIsHandledAndAnswered() async throws {
    let f = Fixture()
    let id = UUID().uuidString
    try f.receive(.intent(id: "1", session: id, promptID: nil, intent: .interrupt))
    await f.settle()
    #expect(try f.link.messages() == [.result(id: "1", result: .ok)])
    #expect(f.control.calls == ["interrupt"])
}

@Test @MainActor func aRefusalIsReportedNotSwallowed() async throws {
    let f = Fixture()
    f.control.prompt = nil
    try f.receive(.intent(id: "9", session: UUID().uuidString, promptID: "tool-1", intent: .deny))
    await f.settle()
    #expect(try f.link.messages() == [.result(id: "9", result: .refused(reason: .promptGone))])
}

@Test @MainActor func tooManyIntentsAreRefusedWithoutReachingTheStore() async throws {
    let f = Fixture(limit: 1)
    let id = UUID().uuidString
    try f.receive(.intent(id: "1", session: id, promptID: nil, intent: .interrupt))
    try f.receive(.intent(id: "2", session: id, promptID: nil, intent: .interrupt))
    await f.settle()
    let messages = try f.link.messages()
    #expect(messages.contains(.result(id: "2", result: .refused(reason: .rateLimited))))
    #expect(f.control.calls == ["interrupt"])
}

@Test @MainActor func aRevokedPhoneIsDisconnectedOnItsNextMessage() throws {
    let f = Fixture()
    f.phones.revoke(try #require(f.phones.phone(for: phoneKey)))
    try f.receive(.subscribe)
    #expect(f.link.closed)
    #expect(f.connection.isClosed)
    #expect(try f.link.messages().isEmpty)
}

@Test @MainActor func revocationPreventsAnAlreadyQueuedIntent() async throws {
    let f = Fixture()
    try f.receive(.intent(id: "1", session: UUID().uuidString, promptID: nil, intent: .interrupt))
    f.phones.revoke(try #require(f.phones.phone(for: phoneKey)))
    await f.settle()
    #expect(f.control.calls.isEmpty)
    #expect(f.connection.isClosed)
    #expect(try f.link.messages().isEmpty)
}

@Test @MainActor func closingPreventsAnAlreadyQueuedIntent() async throws {
    let f = Fixture()
    try f.receive(.intent(id: "1", session: UUID().uuidString, promptID: nil, intent: .interrupt))
    f.connection.close()
    await f.settle()
    #expect(f.control.calls.isEmpty)
    #expect(try f.link.messages().isEmpty)
}

@Test @MainActor func oversizedSessionsAreOmittedAndLaterUpdatesAreDelivered() throws {
    var huge = session("A")
    huge.lastMessage = String(repeating: "x", count: RemoteProtocol.maxFrameBytes)
    let f = Fixture(sessions: { [huge, session("B")] })
    try f.receive(.subscribe)
    f.connection.push([session("A"), session("B")])
    f.connection.push([huge, session("B")])
    #expect(try f.link.messages() == [
        .snapshot(sessions: [session("B")]),
        .reviewRequests(requests: []),
        .ownPullRequests(pullRequests: []),
        .ownIssues(issues: []),
        .sessionChanged(session: session("A")),
        .sessionRemoved(id: "A"),
    ])
}

@Test @MainActor func garbageClosesTheConnection() {
    let f = Fixture()
    f.connection.receive(Data([0, 0, 0, 3, 0x6e, 0x6f, 0x70]))
    #expect(f.link.closed)
}

@Test @MainActor func hostileLengthClosesTheConnection() {
    let f = Fixture()
    f.connection.receive(Data([0xFF, 0xFF, 0xFF, 0xFF]))
    #expect(f.link.closed)
}

@Test @MainActor func framesSplitAcrossReadsAreHandled() throws {
    let f = Fixture()
    let data = try FrameCodec.encode(ClientMessage.subscribe)
    for byte in data { f.connection.receive(Data([byte])) }
    #expect(try f.link.messages() == [.snapshot(sessions: [session("A")]), .reviewRequests(requests: []), .ownPullRequests(pullRequests: []), .ownIssues(issues: [])])
}

@Test @MainActor func helloNotesWhenThePhoneWasSeen() throws {
    let f = Fixture()
    try f.receive(.hello(name: "Alex's iPhone"))
    #expect(f.phones.phone(for: phoneKey)?.lastSeen != nil)
}

@Test @MainActor func nothingIsSentAfterClose() throws {
    let f = Fixture()
    try f.receive(.subscribe)
    f.connection.close()
    f.connection.push([session("Z")])
    f.connection.push(requests: [request("PR_1")])
    f.connection.push(pullRequests: [ownPullRequest("PR_9")])
    f.connection.push(issues: [ownIssue("I_9")])
    f.connection.heartbeat()
    // The snapshot, the reviews asked of you, your pull requests and your issues, sent on subscribing.
    #expect(try f.link.messages().count == 4)
}

@Test @MainActor func closingReportsOnce() {
    let f = Fixture()
    var closes = 0
    f.connection.onClose = { _ in closes += 1 }
    f.connection.close()
    f.connection.linkClosed()
    f.connection.close()
    #expect(closes == 1)
}
