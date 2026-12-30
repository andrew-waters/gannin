import Foundation
import GanninCIMetrics
import Testing
@testable import Gannin

/// ci-metrics/ through its Swift bindings, against the results its own tests
/// expect (ci-metrics/fixtures), and the app's use of it.
@MainActor
struct CIMetricsTests {
    private struct Input: Decodable {
        struct Run: Decodable {
            let repo: String, status: String, conclusion: String?, attempt: Int
            let created: Date, started: Date?, updated: Date
        }
        let coveredFrom: [String: Date]
        let runs: [Run]
    }

    private struct Case: Decodable {
        struct Summary: Decodable {
            let runs: Int, runTime: Double, counts: [Int], duration: [Double?]
        }
        struct Periods: Decodable {
            let count: Int
            let used: [Period]
        }
        /// `[start, counts, runTime, duration]`.
        struct Period: Decodable, Equatable {
            let start: Double, counts: [Int], runTime: Double, duration: [Double?]

            init(_ bucket: CiBucket) {
                start = bucket.start
                counts = CIMetricsTests.list(bucket.counts)
                runTime = bucket.runTime
                duration = CIMetricsTests.list(bucket.duration)
            }

            init(from decoder: Decoder) throws {
                var values = try decoder.unkeyedContainer()
                start = try values.decode(Double.self)
                counts = try values.decode([Int].self)
                runTime = try values.decode(Double.self)
                duration = try values.decode([Double?].self)
            }
        }
        struct Repo: Decodable {
            let repo: String, current: Summary, previous: Summary, histogram: [Int], share: Double
        }
        let zone: String, now: Date, days: Int, from: Double, previousFrom: Double
        let current: Summary, previous: Summary
        let hasPrevious: Bool, retried: Int, passedOnRetry: Int, histogram: [Int]
        let byDay: Periods, byWeek: Periods
        let repos: [Repo]
    }

    nonisolated private static func list(_ c: GanninCIMetrics.OutcomeCounts) -> [Int] {
        [c.succeeded, c.failed, c.cancelled, c.skipped, c.running].map(Int.init)
    }

    nonisolated private static func list(_ p: Percentiles) -> [Double?] {
        [p.median, p.p75, p.p90, Double(p.count)]
    }

    private func expect(_ summary: GanninCIMetrics.PeriodSummary, _ expected: Case.Summary, _ label: String) {
        #expect(Int(summary.runs) == expected.runs && summary.runTime == expected.runTime, "\(label)")
        #expect(Self.list(summary.counts) == expected.counts && Self.list(summary.duration) == expected.duration, "\(label)")
    }

    private func fixture<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
        let url = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../ci-metrics/fixtures/\(name)").standardizedFileURL
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try decoder.decode(type, from: Data(contentsOf: url))
    }

    @Test func bindingsGiveTheExpectedResults() throws {
        let input = try fixture(Input.self, "runs.json")
        let runs = input.runs.map {
            CiRun(
                repo: $0.repo, status: $0.status, conclusion: $0.conclusion, attempt: Int64($0.attempt),
                created: $0.created.timeIntervalSince1970, started: $0.started?.timeIntervalSince1970, updated: $0.updated.timeIntervalSince1970
            )
        }
        for expected in try fixture([Case].self, "expected.json") {
            let label = "\(expected.zone) \(expected.now.ISO8601Format()) \(expected.days)"
            // The library's days are Foundation's, as MetricsWindow counts them.
            var calendar = Calendar(identifier: .iso8601)
            calendar.timeZone = try #require(TimeZone(identifier: expected.zone))
            let from = try #require(calendar.date(byAdding: .day, value: -expected.days, to: expected.now))
            let previousFrom = try #require(calendar.date(byAdding: .day, value: -expected.days, to: from))
            #expect(from.timeIntervalSince1970 == expected.from && previousFrom.timeIntervalSince1970 == expected.previousFrom, "\(label)")

            let to = expected.now.timeIntervalSince1970
            let current = runs.filter { $0.created >= expected.from && $0.created < to }
            let previous = runs.filter { $0.created >= expected.previousFrom && $0.created < expected.from }
            expect(ciPeriodSummary(runs: current), expected.current, label)
            expect(ciPeriodSummary(runs: previous), expected.previous, label)
            #expect(ciHasPrevious(coveredFrom: input.coveredFrom.values.map(\.timeIntervalSince1970), previousStart: expected.previousFrom) == expected.hasPrevious, "\(label)")
            #expect(Int(ciRetried(runs: current)) == expected.retried && Int(ciPassedOnRetries(runs: current)) == expected.passedOnRetry, "\(label)")
            #expect(ciHistogram(durations: ciDurations(runs: current).compactMap { $0 }).map(Int.init) == expected.histogram, "\(label)")

            for (granularity, periods) in [(Granularity.day, expected.byDay), (.week, expected.byWeek)] {
                let buckets = ciBuckets(runs: current, granularity: granularity, from: expected.from, to: to, timeZone: expected.zone)
                #expect(buckets.count == periods.count, "\(label)")
                #expect(buckets.filter { Self.list($0.counts) != [0, 0, 0, 0, 0] }.map(Case.Period.init) == periods.used, "\(label)")
            }

            let repos = ciRepoSummaries(current: current, previous: previous, from: expected.from, to: to, timeZone: expected.zone)
            #expect(repos.map(\.repo) == expected.repos.map(\.repo), "\(label)")
            for (repo, wanted) in zip(repos, expected.repos) {
                expect(repo.current, wanted.current, "\(label) \(wanted.repo)")
                expect(repo.previous, wanted.previous, "\(label) \(wanted.repo)")
                #expect(repo.histogram.map(Int.init) == wanted.histogram && repo.share == wanted.share, "\(label) \(wanted.repo)")
            }
        }
    }

    /// The app's metrics over the library: its adapters carry each number
    /// across, in the process's time zone.
    @Test func actionsMetricsReadTheLibrary() throws {
        let now = Date(timeIntervalSince1970: 1_790_000_000)
        func run(_ id: Int, _ conclusion: String, hoursAgo: Double, seconds: Double, attempt: Int = 1) -> WorkflowRun {
            let created = now.addingTimeInterval(-hoursAgo * 3600)
            return WorkflowRun(
                id: id, repo: "acme/api", workflowID: 1, name: "CI", path: "ci.yml", event: "push", branch: "main", headSha: "\(id)",
                runNumber: id, attempt: attempt, status: "completed", conclusion: conclusion, createdAt: created, startedAt: created,
                updatedAt: created.addingTimeInterval(seconds), actor: nil, url: URL(string: "https://example.com")!
            )
        }
        let runs = [run(1, "success", hoursAgo: 2, seconds: 100, attempt: 2), run(2, "failure", hoursAgo: 1, seconds: 400), run(3, "skipped", hoursAgo: 1, seconds: 5)]
        let history = ActionsHistory(
            version: 1, orgLogin: "acme", syncedAt: now,
            repositories: ["acme/api": ActionsRepository(name: "acme/api", defaultBranch: "main", coveredFrom: .distantPast, syncedAt: now)],
            runs: Dictionary(uniqueKeysWithValues: runs.map { ($0.id, $0) }), jobs: [:], jobsAttempt: [:]
        )
        let metrics = ActionsMetrics(history: history, window: MetricsWindow(code: 7), config: OrgConfig(), now: now)

        #expect(metrics.runTime == 500 && metrics.duration.median == 250 && metrics.duration.count == 2)
        #expect(metrics.counts.succeeded == 1 && metrics.counts.failed == 1 && metrics.counts.skipped == 1)
        #expect(metrics.counts.ran == 2 && metrics.counts.failureRate == 0.5 && metrics.counts.successRate == 0.5)
        #expect(metrics.retried == 1 && metrics.passedOnRetry == 1 && metrics.hasPrevious)
        let repo = try #require(metrics.repos.first)
        #expect(repo.share == 1 && repo.histogram.counts == [0, 1, 1, 0, 0, 0] && repo.workflows.count == 1)
        #expect(repo.weeks.map(\.runTime).reduce(0, +) == 500)
        #expect(metrics.buckets(.day).count >= 8 && metrics.buckets(.day).map(\.runTime).reduce(0, +) == 500)
        // Days and weeks start where Foundation, which labels them, has them.
        #expect(metrics.buckets(.day).allSatisfy { Calendar.metrics.startOfDay(for: $0.start) == $0.start })
        #expect(metrics.buckets(.week).allSatisfy { Calendar.metrics.startOfWeek(for: $0.start) == $0.start })
        #expect(metrics.runTimeByRepo(.week).series == ["api"] && metrics.runTimeByRepo(.week).points.map(\.value).reduce(0, +) == 500)
        #expect(DurationHistogram.labels.count == 6 && DurationHistogram.bucket(60) == 0 && DurationHistogram.bucket(61) == 1)
    }
}
