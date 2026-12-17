import Foundation
import Testing
@testable import GanninRemote

private let permission = RemotePrompt.permission(
    id: "tool-1", tool: "Bash", command: "git push origin HEAD", commandTruncated: false,
    choices: [RemoteChoice(number: 1, label: "Yes"), RemoteChoice(number: 2, label: "No")]
)

private let session = RemoteSession(
    id: "A", reference: "acme/app#12", title: "Fix login", kind: "Code", state: .needsYou,
    mode: .attended, modeLabel: "Attended", canGoUnattended: true, prompt: permission, lastMessage: "Pushing"
)

private func roundTrip<M: Codable & Equatable>(_ message: M) throws -> M {
    var decoder = FrameDecoder()
    decoder.append(try FrameCodec.encode(message))
    let payload = try #require(try decoder.next())
    return try FrameCodec.decode(payload, as: M.self)
}

@Test func clientMessagesRoundTrip() throws {
    let messages: [ClientMessage] = [
        .hello(name: "Alex's iPhone"),
        .subscribe,
        .intent(id: "1", session: "A", promptID: "tool-1", intent: .choose(number: 2)),
        .intent(id: "2", session: "A", promptID: "q-1", intent: .answer(answers: [RemoteAnswer(question: "Which?", answer: "Option A")])),
        .intent(id: "3", session: "A", promptID: "tool-1", intent: .deny),
        .intent(id: "4", session: "A", promptID: nil, intent: .prompt(text: "run the tests")),
        .intent(id: "5", session: "A", promptID: nil, intent: .interrupt),
        .intent(id: "6", session: "A", promptID: nil, intent: .setMode(mode: .unattended)),
        .intent(id: "7", session: "A", promptID: nil, intent: .postReview(event: .requestChanges, revision: "ab12")),
        .intent(id: "8", session: "A", promptID: nil, intent: .dismissFinding(key: "a.swift:3:Rename", dismissed: true)),
        .intent(id: "11", session: "A", promptID: nil, intent: .finish(kind: .stale)),
        .reviewPreview(id: "9", session: "A", fresh: true),
        .fullMessage(id: "10", session: "A"),
        .startReview(id: "12", pullRequest: "PR_1"),
        .intent(id: "13", session: "A", promptID: nil, intent: .reviewAgain),
        .startIssue(id: "14", issue: "I_1", start: .work, record: true),
        .startIssue(id: "15", issue: "I_1", start: .plan, record: false),
    ]
    for message in messages { #expect(try roundTrip(message) == message) }
}

private let preview = RemoteReviewPreview(
    revision: "ab12", reference: "acme/app#12", summary: "Looks good apart from naming.", isOwnPullRequest: false,
    suggested: .approve, outOfDate: "2 new commits", commentCheckFailed: nil,
    findings: [
        RemoteFinding(key: "a.swift:3:Rename", path: "a.swift", line: 3, severity: "minor", comment: "Rename this.", placement: .inline),
        RemoteFinding(key: "b.swift:0:Docs", path: "b.swift", line: nil, severity: nil, comment: "Docs.", placement: .leftOut, saidBy: "sam"),
    ],
    ownComments: 1, threads: [RemoteThread(path: "a.swift", line: 9, body: "Why?")]
)

@Test func serverMessagesRoundTrip() throws {
    let question = RemotePrompt.question(
        id: "q-1",
        items: [RemoteQuestionItem(header: "Plan", question: "Which?", options: [RemoteOption(label: "A", description: "first")], multiSelect: false)]
    )
    var asking = session
    asking.prompt = question
    var reviewing = session
    reviewing.pullRequests = [RemotePullRequest(
        id: "PR_1", reference: "acme/app#12", title: "Fix login", url: "https://github.com/acme/app/pull/12", state: .open,
        decision: .changesRequested, conflicting: true, checksFailed: 1, checksPending: 2, checksPassed: 3
    )]
    reviewing.review = RemoteReviewSummary(
        verdict: .requestChanges, headline: "Needs a test", risk: "medium", effort: 2, findings: 4,
        posted: .comment, postedAt: Date(timeIntervalSince1970: 1_800_000_000), postedLatest: false, canPost: true, canReviewAgain: true
    )
    reviewing.finish = .review
    let messages: [ServerMessage] = [
        .hello(macName: "Studio"),
        .snapshot(sessions: [session, asking, reviewing]),
        .sessionChanged(session: session),
        .sessionRemoved(id: "A"),
        .result(id: "1", result: .ok),
        .result(id: "2", result: .refused(reason: .promptGone)),
        .result(id: "3", result: .failed(message: "GitHub didn't take it")),
        .reviewPreview(id: "4", result: .ready(preview: preview)),
        .reviewPreview(id: "5", result: .refused(reason: .reviewNotReady)),
        .reviewPreview(id: "6", result: .failed(message: "Offline")),
        .fullMessage(id: "7", text: "Done.\n\nAll tests pass.", cut: false),
        .fullMessage(id: "8", text: nil, cut: false),
        .reviewRequests(requests: [
            RemoteReviewRequest(id: "PR_2", reference: "acme/app#13", title: "Add search", url: "https://github.com/acme/app/pull/13",
                                author: "sam", isDraft: true, updatedAt: Date(timeIntervalSince1970: 1_800_000_000)),
            RemoteReviewRequest(id: "PR_3", reference: "acme/other#1", title: "Bump", url: "https://github.com/acme/other/pull/1",
                                author: nil, isDraft: false, updatedAt: Date(timeIntervalSince1970: 1_800_000_000), cannotStart: "No project covers it."),
        ]),
        .reviewStarted(id: "9", result: .started(session: "B")),
        .reviewStarted(id: "10", result: .refused(reason: .notRequested)),
        .reviewStarted(id: "11", result: .failed(message: "Gannin is closing.")),
        .ownPullRequests(pullRequests: [
            RemoteOwnPullRequest(id: "PR_4", org: "acme", reference: "acme/app#14", title: "Add filters", url: "https://github.com/acme/app/pull/14",
                                 standing: "Changes requested", tone: .critical, checks: .failing, updatedAt: Date(timeIntervalSince1970: 1_800_000_000)),
            RemoteOwnPullRequest(id: "PR_5", org: "sam", reference: "sam/dotfiles#2", title: "Tidy", url: "https://github.com/sam/dotfiles/pull/2",
                                 standing: "No review needed", tone: .quiet, checks: nil, updatedAt: Date(timeIntervalSince1970: 1_800_000_000)),
        ]),
        .ownIssues(issues: [
            RemoteOwnIssue(id: "I_1", org: "acme", reference: "acme/app#20", title: "Search is slow", url: "https://github.com/acme/app/issues/20",
                           status: "In progress, 3d", inProgress: true, movedAt: Date(timeIntervalSince1970: 1_800_000_000),
                           workSession: "C", planSession: "D", asksToRecordIn: "acme/harness"),
            RemoteOwnIssue(id: "I_2", org: "acme", reference: "acme/other#4", title: "Logo", url: "https://github.com/acme/other/issues/4",
                           status: "Open", inProgress: false, movedAt: Date(timeIntervalSince1970: 1_800_000_000), cannotStart: "No project covers it."),
        ]),
        .issueStarted(id: "12", result: .started(session: "C")),
        .issueStarted(id: "13", result: .refused(reason: .notYourIssue)),
        .heartbeat,
    ]
    for message in messages { #expect(try roundTrip(message) == message) }
}

@Test func aPreviewIsCutToFitOneFrame() throws {
    var large = preview
    large.summary = String(repeating: "s", count: RemoteReviewPreview.maxSummary * 4)
    // Four bytes each in UTF-8, so even the 100 findings the cap keeps, cut to 1,000 characters,
    // are well over a frame: the loop has to drop more.
    large.findings = (0..<300).map { (index: Int) in
        RemoteFinding(key: "f\(index)", path: "file\(index).swift", line: index, severity: "nit", comment: String(repeating: "🦉", count: 5000), placement: .inline)
    }
    let fitted = large.fitted()
    #expect(fitted.summary.count == RemoteReviewPreview.maxSummary)
    #expect(fitted.findings.count < RemoteReviewPreview.maxFindings)
    #expect(!fitted.findings.isEmpty)
    #expect(fitted.findings.allSatisfy { $0.comment.count <= RemoteReviewPreview.maxComment })
    #expect(fitted.findings.count + fitted.findingsNotShown == 300)
    #expect(!fitted.isComplete)
    // It must encode: the Mac closes the connection on a message too large to send.
    _ = try FrameCodec.encode(ServerMessage.reviewPreview(id: UUID().uuidString, result: .ready(preview: fitted)))
    #expect(preview.fitted() == preview)
}

@Test func theMostPullRequestsAtTheLongestFitOneFrame() throws {
    // At four bytes a character, the most any single code point takes. A character of several
    // code points can take more, which `RemoteList.fitting` handles.
    let long = String(repeating: "😀", count: RemoteOwnPullRequest.maxText)
    let pullRequests = (0..<RemoteOwnPullRequest.maxPullRequests).map { index in
        RemoteOwnPullRequest(id: "PR_kwDOAbCdEf\(index)", org: "acme-industries", reference: "acme-industries/platform-services#\(10_000 + index)",
                             title: long, url: "https://github.com/acme-industries/platform-services/pull/\(10_000 + index)",
                             standing: long, tone: .info, checks: .running, updatedAt: Date(timeIntervalSince1970: 1_800_000_000))
    }
    #expect(try FrameCodec.encode(ServerMessage.ownPullRequests(pullRequests: pullRequests)).count <= RemoteProtocol.maxFrameBytes)
}

@Test func theMostIssuesAtTheLongestFitOneFrame() throws {
    // At four bytes a character, as above. The project name is GitHub's longest owner and
    // repository (39 and 100 characters).
    let long = String(repeating: "😀", count: RemoteOwnIssue.maxText)
    let project = String(repeating: "o", count: 39) + "/" + String(repeating: "r", count: 100)
    let issues = (0..<RemoteOwnIssue.maxIssues).map { index in
        RemoteOwnIssue(id: "I_kwDOAbCdEf\(index)", org: "acme-industries", reference: "acme-industries/platform-services#\(10_000 + index)",
                       title: long, url: "https://github.com/acme-industries/platform-services/issues/\(10_000 + index)",
                       status: long, inProgress: true, movedAt: Date(timeIntervalSince1970: 1_800_000_000),
                       workSession: UUID().uuidString, planSession: UUID().uuidString, cannotStart: long, asksToRecordIn: project)
    }
    #expect(try FrameCodec.encode(ServerMessage.ownIssues(issues: issues)).count <= RemoteProtocol.maxFrameBytes)
}

@Test func aListWhoseCharactersTakeManyBytesIsCutToFitOneFrame() throws {
    // One character, as the caps count, of 25 bytes.
    let family = String(repeating: "👨‍👩‍👧‍👦", count: RemoteOwnIssue.maxText)
    let issues = (0..<RemoteOwnIssue.maxIssues).map { index in
        RemoteOwnIssue(id: "I_\(index)", org: "acme", reference: "acme/app#\(index)", title: family, url: "https://github.com/acme/app/issues/\(index)",
                       status: family, inProgress: false, movedAt: Date(timeIntervalSince1970: 1_800_000_000))
    }
    #expect(family.count == RemoteOwnIssue.maxText)
    #expect(throws: FrameError.self) { try FrameCodec.encode(ServerMessage.ownIssues(issues: issues)) }
    let fitted = RemoteList.fitting(issues) { .ownIssues(issues: $0) }
    #expect(!fitted.isEmpty)
    #expect(fitted.count < issues.count)
    #expect(fitted == Array(issues.prefix(fitted.count)))
    _ = try FrameCodec.encode(ServerMessage.ownIssues(issues: fitted))
    #expect(RemoteList.fitting(Array(issues.prefix(2))) { .ownIssues(issues: $0) }.count == 2)
}

@Test func aReplyTooLongForAFrameIsCutToFit() throws {
    let short = "Done."
    #expect(RemoteFullMessage.fitting(short) == (short, false))
    // Control characters are six bytes each once escaped, so this is far over a frame encoded.
    let long = String(repeating: "\u{01}", count: RemoteProtocol.maxFrameBytes)
    let fitted = RemoteFullMessage.fitting(long)
    #expect(fitted.cut && !fitted.text.isEmpty && long.hasPrefix(fitted.text))
    _ = try FrameCodec.encode(ServerMessage.fullMessage(id: UUID().uuidString, text: fitted.text, cut: true))
}

@Test func reviewIntentsNameNoPromptAndNeedTheirFields() {
    let post = RemoteIntent.postReview(event: .approve, revision: "ab12")
    #expect(!post.answersPrompt && post.invalidReason == nil)
    #expect(RemoteIntent.postReview(event: .approve, revision: "").invalidReason == .invalid)
    #expect(RemoteIntent.dismissFinding(key: "", dismissed: true).invalidReason == .invalid)
    let finish = RemoteIntent.finish(kind: .merged)
    #expect(!finish.answersPrompt && finish.invalidReason == nil)
}

@Test func framesSplitAcrossReadsAreReassembled() throws {
    let data = try FrameCodec.encode(ServerMessage.heartbeat) + FrameCodec.encode(ServerMessage.hello(macName: "Studio"))
    var decoder = FrameDecoder()
    var payloads: [Data] = []
    for byte in data {
        decoder.append(Data([byte]))
        while let payload = try decoder.next() { payloads.append(payload) }
    }
    #expect(payloads.count == 2)
    #expect(try FrameCodec.decode(payloads[1], as: ServerMessage.self) == .hello(macName: "Studio"))
}

@Test func twoFramesInOneReadAreBothReturned() throws {
    var decoder = FrameDecoder()
    decoder.append(try FrameCodec.encode(ClientMessage.subscribe) + FrameCodec.encode(ClientMessage.hello(name: "x")))
    #expect(try decoder.next() != nil)
    #expect(try decoder.next() != nil)
    #expect(try decoder.next() == nil)
}

@Test func hostileLengthIsRefusedBeforeBuffering() {
    var decoder = FrameDecoder()
    decoder.append(Data([0xFF, 0xFF, 0xFF, 0xFF]))
    #expect(throws: FrameError.self) { try decoder.next() }
}

@Test func oversizeMessageIsRefusedOnEncode() {
    var big = session
    big.lastMessage = String(repeating: "x", count: RemoteProtocol.maxFrameBytes)
    #expect(throws: FrameError.self) { try FrameCodec.encode(ServerMessage.sessionChanged(session: big)) }
}

@Test func snapshotsFitTheEncodedBudgetWithLongCommandsAndEscapedUnicode() throws {
    let sessions = (0..<60).map { index in
        var item = session
        item.id = String(index)
        item.title = String(repeating: "😀", count: 200)
        item.lastMessage = String(repeating: "\"\n", count: 140)
        item.prompt = .permission(id: "tool-\(index)", tool: "Bash", command: String(repeating: "x", count: 4096), commandTruncated: false, choices: [RemoteChoice(number: 1, label: "Yes")])
        return item
    }
    #expect(throws: FrameError.self) { try FrameCodec.encode(ServerMessage.snapshot(sessions: sessions)) }
    let fitted = RemoteSnapshot.fitting(sessions)
    #expect(!fitted.isEmpty)
    #expect(fitted.count < sessions.count)
    #expect(fitted == Array(sessions.prefix(fitted.count)))
    #expect(try FrameCodec.encode(ServerMessage.snapshot(sessions: fitted)).count <= RemoteProtocol.maxFrameBytes + 4)
    #expect(throws: FrameError.self) { try FrameCodec.encode(ServerMessage.snapshot(sessions: fitted + [sessions[fitted.count]])) }
}

@Test func oversizedQuestionsAndOptionsDoNotPreventOtherSessionsFromBeingSent() throws {
    for oversizedOptions in [false, true] {
        var asking = session
        let huge = String(repeating: "😀\"\n", count: RemoteProtocol.maxFrameBytes)
        asking.prompt = .question(id: "question", items: [RemoteQuestionItem(
            header: "Pick", question: oversizedOptions ? "Which?" : huge,
            options: [RemoteOption(label: "A", description: oversizedOptions ? huge : "first")], multiSelect: false
        )])
        let fitted = RemoteSnapshot.fitting([asking, session])
        #expect(fitted == [session])
        #expect(try roundTrip(ServerMessage.snapshot(sessions: fitted)) == .snapshot(sessions: [session]))
    }
}

@Test func otherVersionIsReportedAsSuch() throws {
    let payload = Data(#"{"v":99,"m":{"somethingNew":{}}}"#.utf8)
    #expect(throws: FrameError.unsupportedVersion(99)) { try FrameCodec.decode(payload, as: ServerMessage.self) }
}

@Test func unknownMessageInThisVersionIsMalformed() {
    let payload = Data(#"{"v":\#(RemoteProtocol.version),"m":{"somethingNew":{}}}"#.utf8)
    #expect(throws: FrameError.malformed) { try FrameCodec.decode(payload, as: ServerMessage.self) }
}

@Test func garbageIsMalformed() {
    #expect(throws: FrameError.malformed) { try FrameCodec.decode(Data("nope".utf8), as: ServerMessage.self) }
}

@Test func intentsAreValidatedWhateverTheSession() {
    #expect(RemoteIntent.prompt(text: "go").invalidReason == nil)
    #expect(RemoteIntent.prompt(text: "  \n").invalidReason == .invalid)
    #expect(RemoteIntent.prompt(text: String(repeating: "a", count: RemoteProtocol.maxPromptBytes + 1)).invalidReason == .tooLarge)
    #expect(RemoteIntent.answer(answers: []).invalidReason == .invalid)
    #expect(RemoteIntent.choose(number: 0).invalidReason == .invalid)
    #expect(RemoteIntent.setMode(mode: .other).invalidReason == .invalid)
    #expect(RemoteIntent.deny.invalidReason == nil)
}

@Test func onlyDecisionsNeedAPromptID() {
    #expect(RemoteIntent.deny.answersPrompt)
    #expect(RemoteIntent.choose(number: 1).answersPrompt)
    #expect(RemoteIntent.answer(answers: [RemoteAnswer(question: "q", answer: "a")]).answersPrompt)
    #expect(!RemoteIntent.interrupt.answersPrompt)
    #expect(!RemoteIntent.prompt(text: "x").answersPrompt)
    #expect(!RemoteIntent.setMode(mode: .attended).answersPrompt)
}

@Test func commandsAreCutAtACharacterBoundary() {
    #expect(RemotePrompt.truncated("ls") == ("ls", false))
    // Each "é" is two bytes, so an odd limit would split one if cut by bytes.
    let long = String(repeating: "é", count: RemoteProtocol.maxCommandBytes)
    let cut = RemotePrompt.truncated(long)
    #expect(cut.wasCut)
    #expect(cut.text.utf8.count <= RemoteProtocol.maxCommandBytes)
    #expect(cut.text.allSatisfy { $0 == "é" })
}

@Test func promptIDIsTheCaseID() {
    #expect(permission.id == "tool-1")
    #expect(RemotePrompt.question(id: "q", items: []).id == "q")
}

@Test func diffNamesChangedAndRemovedSessions() {
    var changed = session
    changed.state = .working
    changed.prompt = nil
    var other = session
    other.id = "B"
    let diff = RemoteSessionDiff.between(old: [session, other], new: [changed])
    #expect(diff.changed == [changed])
    #expect(diff.removed == ["B"])
    #expect(RemoteSessionDiff.between(old: [session], new: [session]).changed.isEmpty)
}

@Test func newSessionsAreChanged() {
    #expect(RemoteSessionDiff.between(old: [], new: [session]).changed == [session])
}

@Test func rateLimiterAllowsALimitPerWindow() {
    var limiter = IntentRateLimiter(limit: 2, window: 10)
    let start = Date(timeIntervalSince1970: 1_000)
    // #expect can't call a mutating method as its whole expression, so each result is bound first.
    let first = limiter.allow(at: start)
    let second = limiter.allow(at: start.addingTimeInterval(1))
    let third = limiter.allow(at: start.addingTimeInterval(2))
    let afterWindow = limiter.allow(at: start.addingTimeInterval(10.5))
    #expect(first)
    #expect(second)
    #expect(!third)
    #expect(afterWindow)
}

@Test func refusalsRoundTrip() throws {
    for reason in RemoteRefusal.allCases {
        #expect(try roundTrip(RemoteResult.refused(reason: reason)) == .refused(reason: reason))
    }
}
