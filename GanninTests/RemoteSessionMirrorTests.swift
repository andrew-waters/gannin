import Foundation
import GanninRemote
import Testing
@testable import Gannin

/// Which sessions the phone is sent.
@MainActor
struct RemoteSessionMirrorTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "RemoteSessionMirrorTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "RemoteSessionMirrorTests-\(UUID().uuidString)"
    private var defaults: UserDefaults { UserDefaults(suiteName: suite)! }

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: defaults)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        defaults.removePersistentDomain(forName: suite)
    }

    private func session(parent: UUID? = nil, reviewer: Bool = false, reviewOf number: Int? = nil) -> CodeSession {
        let issue = IssueReference(org: "acme", id: "I_1", number: 1, title: "Issue 1", repo: "acme/app",
                                   url: URL(string: "https://github.com/acme/app/issues/1")!)
        var made = CodeSession(id: UUID(), issue: issue, repo: "acme/harness", branch: "b1", createdAt: .now,
                               harnessRepo: "acme/harness", harnessPath: "~/Code/acme/harness")
        made.parentID = parent
        made.isReviewer = reviewer
        made.reviewOf = number.map {
            PullRequestReference(org: "acme", id: "PR_\($0)", number: $0, title: "PR \($0)", repo: "acme/app",
                                 url: URL(string: "https://github.com/acme/app/pull/\($0)")!)
        }
        return made
    }

    @Test func aWorkSessionsReviewerIsListedOnlyWhileItNeedsYou() {
        defer { clean() }
        let live = store()
        let work = session()
        let reviewer = session(parent: work.id, reviewer: true)
        let tester = session(parent: work.id)
        for made in [work, reviewer, tester] { live.add(made) }
        #expect(RemoteSessionMirror.isListed(work, state: .idle, in: live))
        #expect(!RemoteSessionMirror.isListed(reviewer, state: .working, in: live))
        #expect(!RemoteSessionMirror.isListed(reviewer, state: .idle, in: live))
        #expect(RemoteSessionMirror.isListed(reviewer, state: .needsYou, in: live))
        // A helper that isn't a reviewer does work of its own.
        #expect(RemoteSessionMirror.isListed(tester, state: .working, in: live))
    }

    @Test func onlyAReviewCanBeReviewedAgain() async {
        defer { clean() }
        let live = store()
        let review = session(reviewer: true, reviewOf: 7)
        let work = session()
        live.add(review)
        live.add(work)
        // Not running, so it would be resumed to look again.
        #expect(live.canReviewAgain(review.id))
        #expect(!live.canReviewAgain(work.id))
        #expect(await live.remoteReviewAgain(work.id) == .refused(reason: .notAReview))
    }

    @Test func finishedReviewsAndEndedPlansAreNotListed() {
        defer { clean() }
        let live = store()
        var review = session(reviewer: true, reviewOf: 7)
        live.add(review)
        #expect(RemoteSessionMirror.isListed(review, state: .idle, in: live))
        review.archivedAt = .now
        #expect(!RemoteSessionMirror.isListed(review, state: .idle, in: live))
    }

    @Test func aFinishedReviewsStepsAreNotListed() {
        defer { clean() }
        let live = store()
        let review = session(reviewer: true, reviewOf: 7)
        let step = session(parent: review.id, reviewer: true, reviewOf: 7)
        for made in [review, step] { live.add(made) }
        live.update(review.id) { $0.archivedAt = .now }
        #expect(!RemoteSessionMirror.isListed(step, state: .idle, in: live))
        #expect(!RemoteSessionMirror.isListed(step, state: .needsYou, in: live))
    }

    @Test func eachKindIsOfferedItsOwnFinish() {
        defer { clean() }
        let live = store()
        let review = session(reviewer: true, reviewOf: 7)
        let step = session(parent: review.id, reviewer: true, reviewOf: 7)
        let work = session()
        var finished = session(reviewOf: 8)
        finished.archivedAt = .now
        for made in [review, step, work, finished] { live.add(made) }
        #expect(live.remoteFinish(review.id) == .review)
        // A helper goes with its session; a finished review is already history.
        #expect(live.remoteFinish(step.id) == nil)
        #expect(live.remoteFinish(finished.id) == nil)
        // New, with no PRs: the Mac doesn't offer Finish and Clean Up yet.
        #expect(live.remoteFinish(work.id) == nil)
    }

    @Test func aPlanIsEndedNotCleanedUpAndLeavesTheList() async {
        defer { clean() }
        let live = store()
        var plan = session()
        plan.planning = PlanningInfo(topic: "Topic", documentPath: nil, slug: "topic")
        live.add(plan)
        #expect(live.remoteFinish(plan.id) == .plan)
        #expect(await live.remoteFinish(plan.id, as: .merged) == .refused(reason: .cannotFinish))
        #expect(await live.remoteFinish(plan.id, as: .plan) == .ok)
        // Kept, ended, for Rituals › Planning: its worktree holds planning.json.
        let ended = live.sessions[plan.id]
        #expect(ended?.archivedAt != nil)
        if let ended { #expect(!RemoteSessionMirror.isListed(ended, state: .stopped, in: live)) }
        #expect(live.remoteFinish(plan.id) == nil)
    }

    @Test func aFinishTheMacWouldNotOfferIsRefused() async {
        defer { clean() }
        let live = store()
        let work = session()
        live.add(work)
        #expect(await live.remoteFinish(work.id, as: .merged) == .refused(reason: .cannotFinish))
        #expect(await live.remoteFinish(work.id, as: .review) == .refused(reason: .cannotFinish))
        #expect(live.sessions[work.id] != nil)
    }

    @Test func aPullRequestReviewsSpecialistsAreListedOnlyWhileOneNeedsYou() {
        defer { clean() }
        let live = store()
        let review = session(reviewer: true, reviewOf: 7)
        // As `startStep` makes it: a reviewer helper of the review, with no `reviewOf` of its own.
        let step = session(parent: review.id, reviewer: true)
        for made in [review, step] { live.add(made) }
        #expect(RemoteSessionMirror.isListed(review, state: .working, in: live))
        #expect(!RemoteSessionMirror.isListed(step, state: .working, in: live))
        #expect(RemoteSessionMirror.isListed(step, state: .needsYou, in: live))
    }
}
