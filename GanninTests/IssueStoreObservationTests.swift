import Foundation
import Testing
@testable import Gannin

/// What an issue edit invalidates: the readers of that org's history, and
/// nothing of another org's.
struct IssueStoreObservationTests {
    /// Whether an observed read has been invalidated.
    nonisolated final class Probe: @unchecked Sendable {
        nonisolated(unsafe) var fired = false
    }

    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func record(_ id: String) -> IssueRecord {
        IssueRecord(
            id: id, number: 3, title: "Issue \(id)", url: URL(string: "https://github.com/acme/api/issues/3")!, repo: "acme/api",
            author: "sam", assignees: ["kim"], labels: ["bug"], issueType: nil, milestone: nil, parentID: nil,
            createdAt: at(0), closedAt: nil, stateReason: nil, statusChanges: [],
            assignedAt: [], reopenedAt: [], subIssuesAddedAt: [], linkedPullRequests: [], mentionedInPullRequests: nil,
            projectFields: [], updatedAt: at(10)
        )
    }

    private func history(_ org: String, _ ids: [String]) -> IssueHistory {
        IssueHistory(orgLogin: org, coveredFrom: at(0), syncedAt: at(1), openFetchedAt: at(1), issues: Dictionary(uniqueKeysWithValues: ids.map { ($0, record($0)) }))
    }

    /// Runs `read` and returns a probe that fires when anything it read changes.
    private func watch(_ read: () -> Void) -> Probe {
        let probe = Probe()
        withObservationTracking(read) { probe.fired = true }
        return probe
    }

    /// A store holding a history for "acme" (issues a and b) and "beta" (x).
    private func loadedStore(_ shared: SharedIssueStore, _ directory: URL) -> IssueStore {
        let store = IssueStore(auth: AuthStore(), activity: SyncActivity(), issueStore: shared, directory: directory)
        store.setHistory(history("acme", ["a", "b"]), for: "acme")
        store.setHistory(history("beta", ["x"]), for: "beta")
        return store
    }

    private func scratch() -> (shared: SharedIssueStore, directory: URL) {
        (SharedIssueStore(folder: "IssueStoreObservationTests-\(UUID().uuidString)"),
         FileManager.default.temporaryDirectory.appending(path: "IssueStoreObservationTests-\(UUID().uuidString)", directoryHint: .isDirectory))
    }

    @Test func anIssueEditInvalidatesOnlyThatOrgsHistoryReaders() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)

        let edited = watch { _ = store.history(for: "acme") }
        let otherOrg = watch { _ = store.history(for: "beta") }
        store.recordLabels(org: "acme", issueID: "a", labels: ["new"])

        #expect(edited.fired)
        #expect(!otherOrg.fired)
        #expect(store.history(for: "acme")?.issues["a"]?.labels == ["new"])
        #expect(store.history(for: "acme")?.issues["b"]?.labels == ["bug"])
    }

    @Test func everyKindOfIssueEditReachesTheHistoryReaders() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)
        let edits: [(String, () -> Void)] = [
            ("assignees", { store.recordAssignees(org: "acme", issueID: "a", assignees: []) }),
            ("status", { store.recordStatusChange(org: "acme", issueID: "a", status: "Done", projectNumber: 1, projectTitle: "Board") }),
            ("added to a board", { store.recordAddedToBoard(org: "acme", issueID: "b", projectNumber: 1, projectTitle: "Board") }),
            ("a field value", { store.recordFieldValue(org: "acme", issueID: "b", projectNumber: 1, projectTitle: "Board", field: "Status", value: .text("Todo")) }),
            ("a board's field values", { store.rewriteFieldValues(org: "acme", projectNumber: 1) { $0["Status"] = .text("Ready") } }),
        ]
        for (name, edit) in edits {
            let reader = watch { _ = store.history(for: "acme") }
            edit()
            #expect(reader.fired, "\(name)")
        }
        #expect(store.history(for: "acme")?.issues["a"]?.assignees == [])
        #expect(store.history(for: "acme")?.issues["a"]?.statusChanges.last?.status == "Done")
        #expect(store.history(for: "acme")?.issues["b"]?.projectFields.first?.values["Status"] == .text("Ready"))
    }

    @Test func rewritingABoardsFieldValuesInvalidatesOnlyThatOrgsReadersAndCoversEveryIssueOnIt() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)
        for id in ["a", "b"] {
            store.recordFieldValue(org: "acme", issueID: id, projectNumber: 1, projectTitle: "Board", field: "Status", value: .text("Todo"))
        }
        store.recordFieldValue(org: "beta", issueID: "x", projectNumber: 1, projectTitle: "Board", field: "Status", value: .text("Todo"))

        let rewritten = watch { _ = store.history(for: "acme") }
        let otherOrg = watch { _ = store.history(for: "beta") }
        store.rewriteFieldValues(org: "acme", projectNumber: 1) { $0["Status"] = .text("Ready") }

        #expect(rewritten.fired)
        #expect(!otherOrg.fired)
        for id in ["a", "b"] {
            #expect(store.history(for: "acme")?.issues[id]?.projectFields.first?.values["Status"] == .text("Ready"))
        }
        #expect(store.history(for: "beta")?.issues["x"]?.projectFields.first?.values["Status"] == .text("Todo"))
    }

    @Test func anotherOrgsHistoryArrivingFirstTimeInvalidatesEveryHistoryReader() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)

        let reader = watch { _ = store.history(for: "acme") }
        store.setHistory(history("gamma", ["g"]), for: "gamma")
        #expect(reader.fired)
    }

    @Test func anEditToAnOrgWithNoHistoryChangesNothing() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)

        let reader = watch { _ = store.history(for: "acme") }
        store.recordLabels(org: "gamma", issueID: "a", labels: ["new"])
        store.recordLabels(org: "acme", issueID: "missing", labels: ["new"])
        #expect(!reader.fired)
    }

    @Test func aHistoryArrivingReplacingOrClearingUpdatesItsReaders() {
        let (shared, directory) = scratch()
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let store = loadedStore(shared, directory)

        let missing = watch { _ = store.history(for: "gamma"); _ = store.isTracking("gamma") }
        store.setHistory(history("gamma", ["g"]), for: "gamma")
        #expect(missing.fired, "a reader that saw no history")

        let held = watch { _ = store.history(for: "acme") }
        store.setHistory(history("acme", ["c"]), for: "acme")
        #expect(held.fired, "a wholesale replace")
        #expect(store.history(for: "acme")?.issues.keys.sorted() == ["c"])

        // The replaced box is still the one readers watch.
        let again = watch { _ = store.history(for: "acme") }
        store.recordLabels(org: "acme", issueID: "c", labels: ["new"])
        #expect(again.fired)

        let before = watch { _ = store.history(for: "beta") }
        store.clear()
        #expect(before.fired, "clear")
        #expect(store.history(for: "beta") == nil)
        #expect(!store.isTracking("beta"))
    }
}
