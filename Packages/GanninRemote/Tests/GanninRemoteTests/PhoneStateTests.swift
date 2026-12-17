import Foundation
import Testing
@testable import GanninRemote

private func make(_ id: String, _ state: RemoteSessionState) -> RemoteSession {
    RemoteSession(id: id, reference: id, title: id, kind: "Code", state: state, mode: .attended, modeLabel: "Attended", canGoUnattended: true)
}

@Test func stateFollowsWhatTheMacSends() {
    var state = RemoteSessionsState()
    state.apply(.hello(macName: "Studio"))
    state.apply(.snapshot(sessions: [make("A", .working), make("B", .idle)]))
    #expect(state.macName == "Studio")
    state.apply(.sessionChanged(session: make("B", .needsYou)))
    state.apply(.sessionChanged(session: make("C", .working)))
    state.apply(.sessionRemoved(id: "A"))
    #expect(state.sessions.map(\.id) == ["B", "C"])
    #expect(state.needsYou.map(\.id) == ["B"])
    #expect(state.session(id: "C")?.state == .working)
    state.apply(.heartbeat)
    state.apply(.result(id: "1", result: .ok))
    #expect(state.sessions.count == 2)
}

@Test func noSessionsMeansNoneOnlyOnceTheSnapshotHasCome() {
    var state = RemoteSessionsState()
    state.apply(.hello(macName: "Studio"))
    #expect(!state.hasSnapshot && state.sessions.isEmpty)
    state.apply(.snapshot(sessions: []))
    #expect(state.hasSnapshot && state.sessions.isEmpty)
}

@Test func sessionsAreGroupedAsTheMacsGridIs() {
    var review = make("R", .idle)
    review.group = .review
    var posted = make("P", .needsYou)
    posted.group = .awaitingAuthor
    var state = RemoteSessionsState()
    state.apply(.snapshot(sessions: [posted, make("W1", .idle), review, make("W2", .needsYou)]))
    let grouped = state.grouped
    #expect(grouped.map(\.group) == [.work, .review, .awaitingAuthor])
    // Within a group, waiting on you first, as in the whole list.
    #expect(grouped[0].sessions.map(\.id) == ["W2", "W1"])
    state.apply(.snapshot(sessions: [make("W1", .idle)]))
    #expect(state.grouped.map(\.group) == [.work])
}

@Test func reviewsAndAwaitingAuthorShareATab() {
    var review = make("R1", .needsYou)
    review.group = .review
    var posted = make("P1", .idle)
    posted.group = .awaitingAuthor
    var state = RemoteSessionsState()
    state.apply(.snapshot(sessions: [make("W1", .idle), posted, review]))
    #expect(state.tabs == [.work, .reviews])
    #expect(state.grouped(in: .work).map(\.group) == [.work])
    #expect(state.grouped(in: .reviews).map(\.group) == [.review, .awaitingAuthor])
    #expect(state.needsYou(in: .reviews).map(\.id) == ["R1"])
    #expect(state.needsYou(in: .work).isEmpty)
    // A tab with no sessions isn't offered.
    state.apply(.snapshot(sessions: [posted]))
    #expect(state.tabs == [.reviews])
}

@Test func reviewsAskedOfYouOpenTheReviewsTabOnTheirOwn() {
    let request = RemoteReviewRequest(id: "PR_1", reference: "acme/app#1", title: "Add search", url: "https://github.com/acme/app/pull/1",
                                      author: "sam", isDraft: false, updatedAt: Date(timeIntervalSince1970: 1_800_000_000))
    var state = RemoteSessionsState()
    state.apply(.snapshot(sessions: [make("W1", .idle)]))
    #expect(state.tabs == [.work])
    state.apply(.reviewRequests(requests: [request]))
    #expect(state.reviewRequests == [request])
    #expect(state.tabs == [.work, .reviews])
    state.apply(.snapshot(sessions: []))
    #expect(state.tabs == [.reviews])
    #expect(!state.isEmpty)
    // The Mac sends the whole list each time, so an empty one clears it.
    state.apply(.reviewRequests(requests: []))
    #expect(state.tabs.isEmpty)
    #expect(state.isEmpty)
}

@Test func yourPullRequestsAreUnknownUntilTheMacSendsThem() {
    let pr = RemoteOwnPullRequest(id: "PR_1", org: "acme", reference: "acme/app#1", title: "Add search", url: "https://github.com/acme/app/pull/1",
                                  standing: "Approved", tone: .good, checks: .passing, updatedAt: Date(timeIntervalSince1970: 1_800_000_000))
    var state = RemoteSessionsState()
    #expect(state.ownPullRequests == nil)
    state.apply(.ownPullRequests(pullRequests: [pr]))
    #expect(state.ownPullRequests == [pr])
    // The whole list each time, so an empty one means none, not unknown.
    state.apply(.ownPullRequests(pullRequests: []))
    #expect(state.ownPullRequests == [])
}

@Test func yourIssuesAreUnknownUntilTheMacSendsThem() {
    let issue = RemoteOwnIssue(id: "I_1", org: "acme", reference: "acme/app#2", title: "Search is slow", url: "https://github.com/acme/app/issues/2",
                               status: "Open", inProgress: false, movedAt: Date(timeIntervalSince1970: 1_800_000_000))
    var state = RemoteSessionsState()
    #expect(state.ownIssues == nil)
    state.apply(.ownIssues(issues: [issue]))
    #expect(state.ownIssues == [issue])
    state.apply(.ownIssues(issues: []))
    #expect(state.ownIssues == [])
}

@Test func aNewSnapshotReplacesEverything() {
    var state = RemoteSessionsState()
    state.apply(.snapshot(sessions: [make("A", .working)]))
    state.apply(.snapshot(sessions: [make("Z", .idle)]))
    #expect(state.sessions.map(\.id) == ["Z"])
}

@Test func sessionsAreOrderedByNeedThenAsSent() {
    var state = RemoteSessionsState()
    state.apply(.snapshot(sessions: [make("stopped", .stopped), make("idle", .idle), make("w1", .working), make("ask1", .needsYou), make("w2", .starting), make("ask2", .needsYou)]))
    #expect(state.ordered.map(\.id) == ["ask1", "ask2", "w1", "w2", "idle", "stopped"])
}

@Test func theLockComesBackAfterTheGracePeriodOnly() {
    let policy = AppLockPolicy(grace: 60)
    let start = Date(timeIntervalSince1970: 1_000)
    #expect(!policy.shouldLock(backgroundedAt: nil, now: start))
    #expect(!policy.shouldLock(backgroundedAt: start, now: start.addingTimeInterval(59)))
    #expect(policy.shouldLock(backgroundedAt: start, now: start.addingTimeInterval(60)))
}

@Test func everyRefusalHasAnExplanation() {
    for reason in RemoteRefusal.allCases {
        #expect(!reason.explanation.isEmpty)
    }
}
