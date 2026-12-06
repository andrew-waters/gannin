import Foundation
import Observation

/// Holds the last value built for a key and returns it while the key is
/// unchanged. Only one value is kept, so a new key replaces the old value.
///
/// Reading and rebuilding don't notify observers: it is read from a view's
/// `body`, where a change to observed state would loop. Callers put what the
/// value depends on in the key.
final class Memo<Key: Equatable, Value> {
    private var key: Key?
    private var value: Value?
    /// How many times `build` has run, for tests.
    private(set) var builds = 0

    func value(for key: Key, build: () -> Value) -> Value {
        if let value, self.key == key { return value }
        let built = build()
        self.key = key
        value = built
        builds += 1
        return built
    }
}

/// What one window derives from the stores: the workload and the metrics,
/// built once per set of inputs rather than on every read of `MainView`.
@Observable
final class WindowModel {
    /// Everything `Workload` and `OrgMetrics` are built from. The history and
    /// snapshot are too large to compare, so their stores' revisions stand in
    /// for them.
    struct Inputs: Equatable {
        var org: String?
        var teamID: String?
        var windowDays: Int
        var showHidden: Bool
        var excludeDrafts: Bool
        var hiddenKeys: Set<String>
        /// The org's settings with the old per-person Hide logins folded in.
        var config: OrgConfig
        /// `OrgMetrics` reads the current time, so its window end moves on
        /// once an hour.
        var hour: Int
        var historyRevision: Int
        var snapshotRevision: Int

        /// The hour as a whole number, so a key changes on the hour.
        static func hour(of date: Date = .now) -> Int {
            Int(date.timeIntervalSinceReferenceDate / 3600)
        }
    }

    struct Built {
        let workload: Workload?
        let metrics: OrgMetrics?
    }

    @ObservationIgnored private let memo = Memo<Inputs, Built>()

    func built(for inputs: Inputs, build: () -> Built) -> Built {
        memo.value(for: inputs, build: build)
    }
}
