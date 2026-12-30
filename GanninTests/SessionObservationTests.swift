import Foundation
import Observation
import Testing
@testable import Gannin

/// A change to one session's record re-runs what read that session, or every
/// session, and nothing that read only another.
@MainActor
struct SessionObservationTests {
    /// Set from `onChange`, which is `@Sendable` and so can't capture a `var`.
    private nonisolated final class Flag: @unchecked Sendable {
        var raised = false
    }

    private let folder = FileManager.default.temporaryDirectory.appending(path: "SessionObservationTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "SessionObservationTests-\(UUID().uuidString)"
    private var defaults: UserDefaults { UserDefaults(suiteName: suite)! }

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: defaults)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        defaults.removePersistentDomain(forName: suite)
    }

    private func session(_ number: Int, parent: UUID? = nil) -> CodeSession {
        let issue = IssueReference(org: "acme", id: "I_\(number)", number: number, title: "Issue \(number)", repo: "acme/app",
                                   url: URL(string: "https://github.com/acme/app/issues/\(number)")!)
        return CodeSession(id: UUID(), issue: issue, repo: "acme/harness", branch: "b\(number)", createdAt: Date(timeIntervalSince1970: Double(number)),
                           harnessRepo: "acme/harness", harnessPath: "~/Code/acme/harness", parentID: parent)
    }

    /// Whether `change` is told to a tracked block that did `read`.
    private func fires(reading read: () -> Void, when change: () -> Void) -> Bool {
        let flag = Flag()
        withObservationTracking { read() } onChange: { flag.raised = true }
        change()
        return flag.raised
    }

    /// Two sessions with a tab each.
    private func pair() -> (SessionStore, CodeSession, CodeSession) {
        let live = store()
        let (one, two) = (session(1), session(2))
        for session in [one, two] {
            live.add(session)
            live.reveal(session.id)
        }
        return (live, one, two)
    }

    /// What a tab's entry and its session's page read of the record.
    private func readTab(_ id: UUID, in live: SessionStore) {
        _ = live.sessions[id]
        _ = live.helpers(of: id)
        _ = live.tabOwner(id)
    }

    @Test func anotherSessionsRecordChangeDoesNotFire() {
        defer { clean() }
        let (live, one, two) = pair()
        let changes: [(inout CodeSession) -> Void] = [
            { $0.name = "Renamed" },
            { $0.pullRequests = [URL(string: "https://github.com/acme/app/pull/9")!] },
            { $0.lastActiveAt = .now },
        ]
        for change in changes {
            #expect(!fires(reading: { readTab(one.id, in: live); _ = live.tabGroups }) { live.update(two.id, change) })
        }
    }

    private func pullRequest(_ number: Int) -> PullRequestReference {
        PullRequestReference(org: "acme", id: "PR_\(number)", number: number, title: "PR \(number)", repo: "acme/app",
                             url: URL(string: "https://github.com/acme/app/pull/\(number)")!)
    }

    private func plan(_ number: Int, about issueNumber: Int) -> CodeSession {
        var plan = session(number)
        plan.planning = PlanningInfo(topic: "Topic", documentPath: nil, slug: "topic", issue: session(issueNumber).issue)
        return plan
    }

    /// The lookups behind a PR's and an issue's badges and buttons.
    private func readLookups(_ number: Int, in live: SessionStore) {
        _ = live.review(of: "PR_\(number)")
        _ = live.isFinishedReview(of: "PR_\(number)", askedAt: nil)
        _ = live.session(forIssue: "I_\(number)")
        _ = live.planningSession(forIssue: "I_\(number)")
    }

    @Test func lookupsByPullRequestOrIssueIgnoreOtherSessions() {
        defer { clean() }
        let (live, _, two) = pair()
        var review = session(3)
        review.reviewOf = pullRequest(3)
        live.add(review)
        // 1 has a session, 9 has nothing to find.
        for number in [1, 9] {
            #expect(!fires(reading: { readLookups(number, in: live) }) { live.update(two.id) { $0.lastActiveAt = .now } })
            #expect(!fires(reading: { readLookups(number, in: live) }) { live.renameTab(review.id, to: "Renamed \(number)") })
        }
        #expect(!fires(reading: { readLookups(9, in: live) }) {
            var another = session(4)
            another.reviewOf = pullRequest(4)
            live.add(another)
            live.add(session(5))
            live.add(plan(6, about: 5))
        })
    }

    @Test func lookupsFireWhenTheirSessionArrives() {
        defer { clean() }
        let live = store()
        var review = session(1)
        review.reviewOf = pullRequest(1)
        #expect(fires(reading: { _ = live.review(of: "PR_1") }) { live.add(review) })
        #expect(fires(reading: { _ = live.session(forIssue: "I_2") }) { live.add(session(2)) })
        let planned = plan(3, about: 4)
        #expect(fires(reading: { _ = live.planningSession(forIssue: "I_4") }) { live.add(planned) })
        #expect(live.review(of: "PR_1")?.id == review.id)
        #expect(live.planningSession(forIssue: "I_4")?.id == planned.id)
        #expect(live.session(forIssue: "I_3") == nil)

        live.update(planned.id) { $0.archivedAt = .now }
        #expect(live.planningSession(forIssue: "I_4") == nil)
        live.remove(review.id)
        #expect(live.review(of: "PR_1") == nil)
    }

    @Test func itsOwnRenameFires() {
        defer { clean() }
        let (live, one, _) = pair()
        #expect(fires(reading: { readTab(one.id, in: live) }) { live.renameTab(one.id, to: "Renamed") })
    }

    @Test func aViewOfEverySessionFiresOnARename() {
        defer { clean() }
        let (live, _, two) = pair()
        #expect(fires(reading: { _ = live.activeNonHelpers }) { live.renameTab(two.id, to: "Renamed") })
    }

    @Test func addingAndRemovingASessionFire() {
        defer { clean() }
        let (live, _, two) = pair()
        #expect(fires(reading: { _ = live.sessions.values }) { live.add(session(3)) })
        #expect(fires(reading: { _ = live.activeNonHelpers }) { live.remove(two.id) })
    }

    @Test func aNewHelperFiresForItsOwnerAlone() {
        defer { clean() }
        let (live, one, two) = pair()
        #expect(!fires(reading: { readTab(one.id, in: live) }) { live.add(session(3, parent: two.id)) })
        #expect(fires(reading: { _ = live.helpers(of: one.id) }) { live.add(session(4, parent: one.id)) })
    }

    @Test func archivingFiresForAViewOfEveryActiveSession() {
        defer { clean() }
        let (live, _, two) = pair()
        #expect(fires(reading: { _ = live.activeNonHelpers }) { live.update(two.id) { $0.archivedAt = .now } })
        #expect(!live.activeNonHelpers.contains { $0.id == two.id })
    }
}
