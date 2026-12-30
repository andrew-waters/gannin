import Foundation
import GanninCIMetrics
import Testing
@testable import Gannin

/// The Swift calculations against ci-metrics/ on the shared fixture, in the
/// process's time zone.
@MainActor
struct CIMetricsParityTests {
    private struct Fixture: Decodable {
        struct Run: Decodable {
            let repo: String, status: String, conclusion: String?, attempt: Int
            let created: Date, started: Date?, updated: Date
        }
        let nows: [Date]
        let coveredFrom: [String: Date]
        let runs: [Run]
    }

    private func same(_ a: PercentileStat, _ b: Percentiles, _ label: String) {
        #expect(a.median == b.median && a.p75 == b.p75 && a.p90 == b.p90 && a.count == Int(b.count), "\(label): \(a) \(b)")
    }

    private func same(_ a: Gannin.OutcomeCounts, _ b: GanninCIMetrics.OutcomeCounts, _ label: String) {
        #expect([a.succeeded, a.failed, a.cancelled, a.skipped, a.running] == [b.succeeded, b.failed, b.cancelled, b.skipped, b.running].map(Int.init), "\(label)")
        #expect(a.ran == Int(ciRan(counts: b)) && a.failureRate == ciFailureRate(counts: b), "\(label) rates")
    }

    private func same(_ a: Gannin.PeriodSummary, _ b: GanninCIMetrics.PeriodSummary, _ label: String) {
        #expect(a.runs == Int(b.runs) && a.runTime == b.runTime, "\(label)")
        same(a.counts, b.counts, label)
        same(a.duration, b.duration, label)
    }

    private func same(_ a: [ActionsBucket], _ b: [CiBucket], _ label: String) {
        #expect(a.map(\.start.timeIntervalSince1970) == b.map(\.start), "\(label) starts")
        for (a, b) in zip(a, b) {
            #expect(a.runTime == b.runTime, "\(label) \(a.start) run time \(a.runTime) \(b.runTime)")
            same(a.counts, b.counts, "\(label) \(a.start)")
            same(a.duration, b.duration, "\(label) \(a.start)")
        }
    }

    private func same(_ a: StackedRunTime, _ b: CiStacked, _ label: String) {
        #expect(a.series == b.series, "\(label)")
        let left = a.points.map { "\($0.start.timeIntervalSince1970) \($0.series) \($0.value)" }.sorted()
        let right = b.points.map { "\($0.start) \($0.series) \($0.value)" }.sorted()
        #expect(left == right, "\(label)")
    }

    @Test func libraryMatchesSwift() throws {
        let url = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../ci-metrics/fixtures/runs.json").standardizedFileURL
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let fixture = try decoder.decode(Fixture.self, from: Data(contentsOf: url))
        let zone = TimeZone.current.identifier
        let asked = ProcessInfo.processInfo.environment["TZ"]
        #expect(zone == (asked == "UTC" ? "GMT" : asked ?? zone), "the zone asked for is the one in use")
        // Santiago skips a midnight, after which the Swift day buckets are an
        // hour off and hold no runs. The library's don't, on purpose.
        let daysDiffer = zone == "America/Santiago"

        let runs = fixture.runs.enumerated().map { id, run in
            WorkflowRun(
                id: id, repo: run.repo, workflowID: 1, name: "CI", path: "ci.yml", event: "push", branch: "main", headSha: "\(id)",
                runNumber: id, attempt: run.attempt, status: run.status, conclusion: run.conclusion, createdAt: run.created,
                startedAt: run.started, updatedAt: run.updated, actor: nil, url: URL(string: "https://example.com")!
            )
        }
        for run in runs {
            let outcome = ciOutcome(status: run.status, conclusion: run.conclusion)
            #expect(run.duration == ciDuration(outcome: outcome, started: run.startedAt?.timeIntervalSince1970, updated: run.updatedAt.timeIntervalSince1970))
            #expect(run.passedOnRetry == ciPassedOnRetry(outcome: outcome, attempt: Int64(run.attempt)))
        }
        func pack(_ runs: [WorkflowRun]) -> [CiRun] {
            runs.map { CiRun(repo: $0.repo, status: $0.status, conclusion: $0.conclusion, attempt: Int64($0.attempt), created: $0.createdAt.timeIntervalSince1970, started: $0.startedAt?.timeIntervalSince1970, updated: $0.updatedAt.timeIntervalSince1970) }
        }
        let repositories = fixture.coveredFrom.mapValues { ActionsRepository(name: "r", defaultBranch: "main", coveredFrom: $0, syncedAt: $0) }
        let history = ActionsHistory(version: 1, orgLogin: "acme", syncedAt: .now, repositories: repositories, runs: Dictionary(uniqueKeysWithValues: runs.map { ($0.id, $0) }), jobs: [:], jobsAttempt: [:])

        for now in fixture.nows {
            for code in [7, 30, 90] + MetricsWindow.calendarCodes {
                let window = MetricsWindow(code: code)
                let label = "\(zone) \(code) \(now.ISO8601Format())"
                let old = ActionsMetrics(history: history, window: window, config: OrgConfig(), now: now)
                let span = window.interval(now: now)
                let before = window.previous(now: now)
                let current = runs.filter { $0.createdAt >= span.start && $0.createdAt < span.end }
                let previous = runs.filter { $0.createdAt >= before.start && $0.createdAt < before.end && $0.createdAt < span.end }
                let packed = pack(current)
                let from = span.start.timeIntervalSince1970
                let to = span.end.timeIntervalSince1970

                let summary = ciPeriodSummary(runs: packed)
                same(old.counts, summary.counts, label)
                same(old.duration, summary.duration, label)
                #expect(old.runTime == summary.runTime, "\(label)")
                #expect(current.compactMap(\.duration) == ciDurations(runs: packed), "\(label)")
                same(old.previous, ciPeriodSummary(runs: pack(previous)), "\(label) previous")
                #expect(old.hasPrevious == ciHasPrevious(coveredFrom: fixture.coveredFrom.values.map(\.timeIntervalSince1970), previousStart: before.start.timeIntervalSince1970), "\(label)")
                #expect(old.retried == Int(ciRetried(runs: packed)) && old.passedOnRetry == Int(ciPassedOnRetries(runs: packed)), "\(label)")

                for (granularity, other) in [(IssueMetrics.Granularity.day, Granularity.day), (.week, .week)] {
                    let items = current.compactMap { run in run.duration.map { CiStackedItem(at: run.createdAt.timeIntervalSince1970, group: run.shortName, duration: $0) } }
                    same(old.runTimeByRepo(granularity), ciStacked(items: items, granularity: other, top: 7, timeZone: zone), "\(label) stacked \(granularity)")
                    if other == .day && daysDiffer { continue }
                    same(old.buckets(granularity), ciBuckets(runs: packed, granularity: other, from: from, to: to, timeZone: zone), "\(label) \(granularity)")
                }
                #expect(DurationHistogram(current.compactMap(\.duration)).counts == ciHistogram(durations: current.compactMap(\.duration)).map(Int.init), "\(label)")

                let repos = ciRepoSummaries(current: packed, previous: pack(previous), from: from, to: to, timeZone: zone)
                #expect(old.repos.map(\.repo) == repos.map(\.repo), "\(label)")
                for (a, b) in zip(old.repos, repos) {
                    same(a.current, b.current, "\(label) \(a.repo)")
                    same(a.previous, b.previous, "\(label) \(a.repo) previous")
                    same(a.weeks, b.weeks, "\(label) \(a.repo) weeks")
                    #expect(a.histogram.counts == b.histogram.map(Int.init) && a.share == b.share, "\(label) \(a.repo)")
                }
            }
        }
    }
}
