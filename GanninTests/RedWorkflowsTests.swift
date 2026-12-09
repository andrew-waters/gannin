import Foundation
import Testing
@testable import Gannin

/// `ActionsMetrics.redWorkflows` stands in for `ActionsMetrics(...).red` on
/// the Dashboard's attention list, so it has to list the same workflows.
@MainActor
final class RedWorkflowsTests {
    private let now = Date(timeIntervalSince1970: 1_790_000_000)
    private let window = MetricsWindow(code: 30)

    private func daysAgo(_ days: Double) -> Date { now.addingTimeInterval(-days * 86_400) }

    private var nextID = 0

    private func run(
        _ workflow: Int, repo: String = "acme/api", daysAgo days: Double, conclusion: String = "success",
        branch: String = "main", event: String = "push"
    ) -> WorkflowRun {
        nextID += 1
        let created = daysAgo(days)
        return WorkflowRun(
            id: nextID, repo: repo, workflowID: workflow, name: "Workflow \(workflow)", path: ".github/workflows/\(workflow).yml",
            event: event, branch: branch, headSha: "sha\(nextID)", runNumber: nextID, attempt: 1, status: "completed",
            conclusion: conclusion, createdAt: created, startedAt: created, updatedAt: created.addingTimeInterval(300),
            actor: "alex", url: URL(string: "https://github.com/\(repo)/actions/runs/\(nextID)")!
        )
    }

    private func history(_ runs: [WorkflowRun], repos: [String] = ["acme/api"]) -> ActionsHistory {
        ActionsHistory(
            version: ActionsHistory.currentVersion, orgLogin: "acme", syncedAt: now,
            repositories: Dictionary(uniqueKeysWithValues: repos.map {
                ($0, ActionsRepository(name: $0, defaultBranch: "main", coveredFrom: daysAgo(90), syncedAt: now))
            }),
            runs: Dictionary(uniqueKeysWithValues: runs.map { ($0.id, $0) }),
            jobs: [:], jobsAttempt: [:]
        )
    }

    @Test func listsWorkflowsWhoseLatestMainRunFailedWithTheStartOfTheStreak() {
        let runs = [
            // Workflow 1: green, failed, failed: red since the first failure.
            run(1, daysAgo: 10), run(1, daysAgo: 6, conclusion: "failure"), run(1, daysAgo: 2, conclusion: "failure"),
            // Workflow 2: failed, then recovered.
            run(2, daysAgo: 6, conclusion: "failure"), run(2, daysAgo: 2),
        ]
        let history = history(runs)
        let red = ActionsMetrics.redWorkflows(history: history, window: window, config: OrgConfig(), now: now)
        #expect(red.map(\.id) == ["acme/api#1"])
        #expect(red.first?.redSince == daysAgo(6))
        #expect(red.first?.name == "Workflow 1")
        #expect(red.first?.shortRepo == "api")
    }

    @Test func leavesOutPRFailuresOtherBranchesAndWorkflowsWithNoRunInTheWindow() {
        let runs = [
            run(1, daysAgo: 5, conclusion: "failure", event: "pull_request"), run(1, daysAgo: 6),
            run(2, daysAgo: 5, conclusion: "failure", branch: "feature"), run(2, daysAgo: 6),
            // Red, but its last run is before the 30-day window.
            run(3, daysAgo: 45, conclusion: "failure"),
        ]
        let red = ActionsMetrics.redWorkflows(history: history(runs), window: window, config: OrgConfig(), now: now)
        #expect(red.isEmpty)
    }

    @Test func leavesOutExcludedRepos() {
        let runs = [run(1, repo: "acme/api", daysAgo: 2, conclusion: "failure"), run(2, repo: "acme/web", daysAgo: 2, conclusion: "failure")]
        var config = OrgConfig()
        config.excludedRepos = ["acme/web"]
        let red = ActionsMetrics.redWorkflows(history: history(runs, repos: ["acme/api", "acme/web"]), window: window, config: config, now: now)
        #expect(red.map(\.id) == ["acme/api#1"])
    }

    @Test func listsTheSameWorkflowsAsTheFullMetrics() {
        let runs = [
            run(1, daysAgo: 10), run(1, daysAgo: 6, conclusion: "failure"), run(1, daysAgo: 2, conclusion: "failure"),
            run(2, daysAgo: 6, conclusion: "failure"), run(2, daysAgo: 2),
            run(3, repo: "acme/web", daysAgo: 4, conclusion: "failure"),
            run(4, daysAgo: 3, conclusion: "failure", event: "pull_request"), run(4, daysAgo: 8),
            run(5, daysAgo: 45, conclusion: "failure"),
        ]
        let history = history(runs, repos: ["acme/api", "acme/web"])
        let config = OrgConfig()
        let full = ActionsMetrics(history: history, window: window, config: config, now: now).red
        let narrow = ActionsMetrics.redWorkflows(history: history, window: window, config: config, now: now)
        #expect(Set(narrow.map(\.id)) == Set(full.map(\.id)))
        #expect(!narrow.isEmpty)
        for workflow in narrow {
            let match = full.first { $0.id == workflow.id }
            #expect(workflow.redSince == match?.defaultBranch?.redSince)
            #expect(workflow.name == match?.name)
            #expect(workflow.repo == match?.repo)
        }
    }
}
