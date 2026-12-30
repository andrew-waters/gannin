import Foundation
import GanninCIMetrics
import Synchronization

// Between the app's Actions types and ci-metrics/, which does their arithmetic.

nonisolated extension RunOutcome {
    init(_ outcome: GanninCIMetrics.Outcome) {
        self = switch outcome {
        case .success: .success
        case .failure: .failure
        case .cancelled: .cancelled
        case .skipped: .skipped
        case .running: .running
        }
    }

    var library: GanninCIMetrics.Outcome {
        switch self {
        case .success: .success
        case .failure: .failure
        case .cancelled: .cancelled
        case .skipped: .skipped
        case .running: .running
        }
    }
}

/// `ciOutcome`, asked once per status and conclusion: pages read a run's
/// outcome for every stored run on each redraw, too often to cross into the
/// library each time.
nonisolated enum CIOutcomes {
    private struct Key: Hashable {
        let status: String
        let conclusion: String?
    }

    private static let known = Mutex<[Key: RunOutcome]>([:])

    static func of(status: String, conclusion: String?) -> RunOutcome {
        let key = Key(status: status, conclusion: conclusion)
        return known.withLock { known in
            if let outcome = known[key] { return outcome }
            let outcome = RunOutcome(ciOutcome(status: status, conclusion: conclusion))
            known[key] = outcome
            return outcome
        }
    }
}

nonisolated extension WorkflowRun {
    var ciRun: CiRun {
        CiRun(
            repo: repo, status: status, conclusion: conclusion, attempt: Int64(attempt),
            created: createdAt.timeIntervalSince1970, started: startedAt?.timeIntervalSince1970, updated: updatedAt.timeIntervalSince1970
        )
    }
}

nonisolated extension Sequence<WorkflowRun> {
    /// The durations of the runs that have one.
    var durations: [TimeInterval] { ciDurations(runs: map(\.ciRun)).compactMap { $0 } }

    var totalDuration: TimeInterval { durations.reduce(0, +) }

    /// The runs that have a duration, each with it.
    var timed: [(run: WorkflowRun, duration: TimeInterval)] {
        let runs = Array(self)
        return zip(runs, ciDurations(runs: runs.map(\.ciRun))).compactMap { run, duration in duration.map { (run, $0) } }
    }
}

nonisolated extension IssueMetrics.Granularity {
    /// The library only buckets runs by day and week.
    var library: GanninCIMetrics.Granularity {
        switch self {
        case .day: return .day
        case .week: return .week
        case .month, .quarter, .year: preconditionFailure("CI runs are bucketed by day or week")
        }
    }
}
