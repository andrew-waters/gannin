import Foundation
import Testing
@testable import Gannin

/// `OrgMetrics` on one fixed history, with an excluded author, an excluded
/// reviewer, a team, a hidden PR and a repo that needs no review. Times are
/// hours before `now`.
struct OrgMetricsTests {
    private let now = Date(timeIntervalSince1970: 1_790_000_000)
    private let hour: TimeInterval = 3600

    private func ago(_ hours: Double) -> Date { now.addingTimeInterval(-hours * hour) }

    private func person(_ login: String) -> Person { Person(login: login, name: nil, avatarUrl: nil) }

    private func pr(
        _ id: String, author: String, repo: String = "acme/api", created: Double, merged: Double,
        reviews: [(String, String, Double)] = [], requests: [(String, Double, Double?)] = []
    ) -> MetricPullRequest {
        MetricPullRequest(
            id: id, number: Int(id.dropFirst()) ?? 0, title: "Title \(id)", url: URL(string: "https://github.com/\(repo)/pull/1")!,
            repo: repo, author: person(author), authorIsBot: false, createdAt: ago(created), mergedAt: ago(merged),
            firstCommitAt: nil, readyAt: nil,
            reviews: reviews.map { MetricReview(login: $0.0, state: $0.1, submittedAt: ago($0.2)) },
            reviewRequests: requests.map { MetricReviewRequest(login: $0.0, requestedAt: ago($0.1), removedAt: $0.2.map(ago)) },
            additions: 10, deletions: 5
        )
    }

    private var history: MetricsHistory {
        let prs = [
            pr("p1", author: "ann", created: 144, merged: 120,
               reviews: [("rae", "APPROVED", 132)], requests: [("rae", 140, nil)]),
            pr("p2", author: "bob", created: 96, merged: 48,
               reviews: [("xan", "COMMENTED", 72), ("rae", "CHANGES_REQUESTED", 60), ("rae", "APPROVED", 53)],
               requests: [("xan", 94, nil), ("rae", 94, nil)]),
            pr("p3", author: "ann", repo: "acme/docs", created: 72, merged: 24),
            // Authored outside the team, reviewed by a team member.
            pr("p4", author: "cat", created: 72, merged: 24,
               reviews: [("bob", "APPROVED", 48)], requests: [("bob", 70, nil)]),
            pr("p5", author: "ann", created: 48, merged: 12),
            pr("p6", author: "eve", created: 48, merged: 24),
            pr("p7", author: "ann", created: 48, merged: 24),
            // The request was withdrawn before the review came in.
            pr("p8", author: "bob", repo: "acme/web", created: 240, merged: 192,
               reviews: [("rae", "APPROVED", 216)], requests: [("rae", 230, 225)]),
            // In the period before the window.
            pr("p9", author: "ann", created: 528, merged: 480,
               reviews: [("rae", "APPROVED", 500)], requests: [("rae", 520, nil)]),
        ]
        return MetricsHistory(
            formatVersion: MetricsHistory.currentFormat, orgLogin: "acme", coveredFrom: ago(24 * 60), syncedAt: now,
            pullRequests: Dictionary(uniqueKeysWithValues: prs.map { ($0.id, $0) }), openedPerWeek: [:]
        )
    }

    private var config: OrgConfig {
        var config = OrgConfig()
        config.excludedAuthors = ["eve", "xan"]
        config.reposWithoutReview = ["acme/docs"]
        return config
    }

    private let team = Team(id: "t", slug: "core", name: "Core", members: ["ann", "bob"])

    private func metrics(team: Team? = nil, hidden: Set<String> = ["p7"], history: MetricsHistory? = nil) -> OrgMetrics {
        OrgMetrics(
            history: history ?? self.history, window: MetricsWindow(code: 14), team: team,
            members: [person("ann"), person("bob")], hidden: hidden, config: config, now: now
        )
    }

    private func near(_ value: TimeInterval?, hours: Double) -> Bool {
        guard let value else { return false }
        return abs(value - hours * hour) < 1
    }

    @Test func countsMergedPullRequestsWithoutExcludedAuthorsOrHiddenOnes() {
        let metrics = metrics()
        #expect(Set(metrics.merged.map(\.id)) == ["p1", "p2", "p3", "p4", "p5", "p8"])
        // p3 and p4 merged at the same moment, so only the times are ordered.
        #expect(metrics.merged.map(\.mergedAt) == metrics.merged.map(\.mergedAt).sorted(by: >), "newest first")
        #expect(metrics.merged.first?.id == "p5")
        #expect(metrics.merged.last?.id == "p8")
        #expect(metrics.pullRequest(id: "p6") == nil, "excluded author")
        #expect(metrics.pullRequest(id: "p7") == nil, "hidden")
        #expect(metrics.pullRequest(id: "p9") == nil, "before the window's whole weeks")
        #expect(Set(metrics.coverage.map(\.id)) == ["p1", "p2", "p3", "p4", "p5", "p8"])
        #expect(metrics.weeks.map(\.merged).reduce(0, +) == 6)
    }

    @Test func measuresCycleTimeAndTimeToFirstReview() {
        let metrics = metrics()
        #expect(metrics.cycleTime.count == 6)
        #expect(near(metrics.cycleTime.median, hours: 48))
        #expect(metrics.timeToFirstReview.count == 4)
        #expect(near(metrics.timeToFirstReview.median, hours: 24))
    }

    @Test func anExcludedReviewerNeverCountsAsAFirstReviewAndTheHistoryIsUntouched() {
        let history = history
        let metrics = metrics(history: history)
        let p2 = metrics.pullRequest(id: "p2")
        #expect(p2?.reviews.map(\.login) == ["rae", "rae"])
        #expect(p2?.reviewRequests.map(\.login) == ["rae"])
        #expect(near(p2?.timeToFirstReview, hours: 36))
        #expect(history.pullRequests["p2"]?.reviews.count == 3)
        #expect(history.pullRequests["p2"]?.reviewRequests.count == 2)
    }

    @Test func flagsMergedWithoutReviewOnlyInReposThatNeedOne() {
        let metrics = metrics()
        #expect(metrics.mergedWithoutReview.map(\.id) == ["p5"], "p3 is in a repo that needs no review")
        #expect(metrics.mergedNeedingReview == 5)
        #expect(metrics.unreviewedShare == 0.2)
        #expect(metrics.mergedWithoutReviewCount == metrics.mergedWithoutReview.count)
    }

    /// An excluded login can be in a PR's reviews only, its review requests
    /// only, or neither; each must give the same result as filtering both.
    @Test func excludedLoginsInReviewsOnlyRequestsOnlyOrNeither() {
        let prs = [
            pr("p10", author: "ann", created: 48, merged: 24, reviews: [("xan", "COMMENTED", 40)]),
            pr("p11", author: "bob", created: 48, merged: 24,
               reviews: [("rae", "APPROVED", 30)], requests: [("xan", 46, nil)]),
            pr("p12", author: "ann", created: 48, merged: 24,
               reviews: [("rae", "APPROVED", 30)], requests: [("rae", 46, nil)]),
        ]
        let history = MetricsHistory(
            formatVersion: MetricsHistory.currentFormat, orgLogin: "acme", coveredFrom: ago(24 * 60), syncedAt: now,
            pullRequests: Dictionary(uniqueKeysWithValues: prs.map { ($0.id, $0) }), openedPerWeek: [:]
        )
        let metrics = metrics(hidden: [], history: history)

        #expect(metrics.pullRequest(id: "p10")?.reviews.isEmpty == true)
        #expect(metrics.pullRequest(id: "p10")?.firstReviewAt == nil)
        #expect(metrics.pullRequest(id: "p11")?.reviewRequests.isEmpty == true)
        #expect(metrics.pullRequest(id: "p11")?.reviews.map(\.login) == ["rae"])
        #expect(metrics.pullRequest(id: "p12")?.reviews.map(\.login) == ["rae"])
        #expect(metrics.pullRequest(id: "p12")?.reviewRequests.map(\.login) == ["rae"])

        #expect(metrics.mergedWithoutReview.map(\.id) == ["p10"])
        #expect(metrics.mergedWithoutReviewCount == 1)
        #expect(metrics.mergedNeedingReview == 3)
        #expect(metrics.reviewOutcomes.map { "\($0.pr.id)-\($0.login)" } == ["p12-rae"])
        let rae = metrics.reviewers.first { $0.person.login == "rae" }
        #expect(rae?.requested == 1)
        #expect(rae?.unrequested == 1, "p11's review wasn't requested once the excluded request is gone")

        #expect(history.pullRequests["p10"]?.reviews.count == 1, "the history keeps what was excluded")
        #expect(history.pullRequests["p11"]?.reviewRequests.count == 1)
    }

    @Test func listsReviewRequestOutcomes() {
        let metrics = metrics()
        let outcomes = metrics.reviewOutcomes
        #expect(Set(outcomes.map { "\($0.pr.id)-\($0.login)" }) == ["p1-rae", "p2-rae", "p4-bob"], "xan is excluded, p8's request was withdrawn")
        #expect(outcomes.allSatisfy { $0.respondedAt != nil })
        let byPR = Dictionary(uniqueKeysWithValues: outcomes.map { ($0.pr.id, $0) })
        #expect(near(byPR["p1"]?.responseTime, hours: 8))
        #expect(near(byPR["p2"]?.responseTime, hours: 34))
        #expect(near(byPR["p4"]?.responseTime, hours: 22))
        #expect(metrics.answeredShare == 1)
    }

    @Test func summarisesReviewers() {
        let metrics = metrics()
        let reviewers = Dictionary(uniqueKeysWithValues: metrics.reviewers.map { ($0.person.login, $0) })
        #expect(Set(reviewers.keys) == ["rae", "bob"])
        #expect(reviewers["rae"]?.requested == 2)
        #expect(reviewers["rae"]?.answered == 2)
        #expect(near(reviewers["rae"]?.responseTime.median, hours: 21))
        #expect(reviewers["bob"]?.requested == 1)
        #expect(reviewers["bob"]?.answered == 1)
        #expect(reviewers.values.allSatisfy { $0.pending == 0 && $0.unrequested == 0 })
    }

    @Test func summarisesPeople() {
        let metrics = metrics()
        let people = Dictionary(uniqueKeysWithValues: metrics.people.map { ($0.person.login, $0) })
        #expect(Set(people.keys) == ["ann", "bob", "cat", "rae"])
        #expect(people["ann"]?.merged == 3)
        #expect(people["bob"]?.merged == 2)
        #expect(people["cat"]?.merged == 1)
        #expect(people["rae"]?.merged == 0)
        #expect(people["rae"]?.reviewsGiven == 3)
        #expect(people["bob"]?.reviewsGiven == 1)
        #expect(people["ann"]?.reviewsGiven == 0)
    }

    @Test func aTeamScopesAuthorsByAuthorAndReviewersByReviewer() {
        let metrics = metrics(team: team)
        #expect(metrics.isTeamScoped)
        #expect(Set(metrics.merged.map(\.id)) == ["p1", "p2", "p3", "p5", "p8"])
        #expect(metrics.pullRequest(id: "p4") == nil, "its author is outside the team")
        #expect(near(metrics.cycleTime.median, hours: 48))
        #expect(near(metrics.timeToFirstReview.median, hours: 24))
        #expect(metrics.mergedWithoutReview.map(\.id) == ["p5"])
        #expect(metrics.mergedNeedingReview == 4)
        #expect(metrics.reviewOutcomes.map { "\($0.pr.id)-\($0.login)" } == ["p4-bob"], "bob is on the team, rae isn't")
        #expect(metrics.reviewOutcomes.first?.pr.title == "Title p4")
        #expect(metrics.reviewers.map(\.person.login) == ["bob"])
        let people = Dictionary(uniqueKeysWithValues: metrics.people.map { ($0.person.login, $0) })
        #expect(Set(people.keys) == ["ann", "bob"])
        #expect(people["ann"]?.merged == 3)
        #expect(people["bob"]?.merged == 2)
        #expect(people["bob"]?.reviewsGiven == 1)
    }

    @Test func hiddenPullRequestsAndPeopleAreLeftOut() {
        let all = metrics(hidden: [])
        #expect(all.pullRequest(id: "p7") != nil)
        #expect(all.merged.count == 7)

        let hiddenPerson = metrics(hidden: ["p7", HiddenStore.personKey("bob")])
        #expect(hiddenPerson.people.contains { $0.person.login == "bob" } == false)
        #expect(hiddenPerson.reviewers.contains { $0.person.login == "bob" } == false)
        #expect(hiddenPerson.merged.count == 6, "hiding a person doesn't hide their PRs from the totals")
    }

    @Test func comparesWithThePeriodBefore() {
        let previous = metrics().previous
        #expect(previous?.merged == 1)
        #expect(near(previous?.cycleTime.median, hours: 48))
        #expect(previous?.answeredShare == 1)
        #expect(previous?.unreviewedShare == 0)
    }
}
