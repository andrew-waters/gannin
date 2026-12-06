import Foundation
import Testing
@testable import Gannin

struct WindowModelTests {
    private func inputs() -> WindowModel.Inputs {
        WindowModel.Inputs(
            org: "acme",
            teamID: nil,
            windowDays: 30,
            showHidden: false,
            excludeDrafts: false,
            hiddenKeys: [],
            config: OrgConfig(),
            hour: 100,
            historyRevision: 1,
            snapshotRevision: 1
        )
    }

    /// Resolves `inputs` and reports whether the memo had to build.
    private func rebuilt(_ memo: Memo<WindowModel.Inputs, Int>, _ inputs: WindowModel.Inputs) -> Bool {
        let before = memo.builds
        _ = memo.value(for: inputs) { before }
        return memo.builds != before
    }

    @Test func sameInputsReturnTheStoredValueWithoutBuilding() {
        let memo = Memo<WindowModel.Inputs, Int>()
        #expect(memo.value(for: inputs()) { 7 } == 7)
        #expect(memo.value(for: inputs()) { 8 } == 7)
        #expect(memo.builds == 1)
    }

    @Test(arguments: [
        ("org", { (i: inout WindowModel.Inputs) in i.org = "other" }),
        ("team", { $0.teamID = "T1" }),
        ("window", { $0.windowDays = 90 }),
        ("showHidden", { $0.showHidden = true }),
        ("excludeDrafts", { $0.excludeDrafts = true }),
        ("hidden keys", { $0.hiddenKeys = ["PR_1"] }),
        ("config", { $0.config.excludedAuthors = ["bot"] }),
        ("hour", { $0.hour = 101 }),
        ("history revision", { $0.historyRevision = 2 }),
        ("snapshot revision", { $0.snapshotRevision = 2 }),
    ] as [(String, @Sendable (inout WindowModel.Inputs) -> Void)])
    func eachInputChangeRebuilds(change: (name: String, apply: @Sendable (inout WindowModel.Inputs) -> Void)) {
        let memo = Memo<WindowModel.Inputs, Int>()
        #expect(rebuilt(memo, inputs()))
        var changed = inputs()
        change.apply(&changed)
        #expect(rebuilt(memo, changed), "\(change.name) should rebuild")
        #expect(!rebuilt(memo, changed), "\(change.name) should then be stored")
    }

    @Test func aNewKeyReplacesTheOldValue() {
        let memo = Memo<WindowModel.Inputs, Int>()
        _ = memo.value(for: inputs()) { 1 }
        var other = inputs()
        other.windowDays = 7
        _ = memo.value(for: other) { 2 }
        // Going back rebuilds: only the latest value is kept alive.
        #expect(memo.value(for: inputs()) { 3 } == 3)
    }

    @Test func theHourChangesOnTheHour() {
        let start = Date(timeIntervalSinceReferenceDate: 3600 * 50)
        #expect(WindowModel.Inputs.hour(of: start) == WindowModel.Inputs.hour(of: start.addingTimeInterval(3599)))
        #expect(WindowModel.Inputs.hour(of: start) != WindowModel.Inputs.hour(of: start.addingTimeInterval(3600)))
    }
}
