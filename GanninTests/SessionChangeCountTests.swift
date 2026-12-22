import Foundation
import Observation
import Testing
@testable import Gannin

/// A session's change count is observed on its own: a view reading it re-runs
/// for that session's edits and not for another's.
@MainActor
struct SessionChangeCountTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "SessionChangeCountTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "SessionChangeCountTests-\(UUID().uuidString)"

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: UserDefaults(suiteName: suite)!)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
    }

    /// Set from `onChange`, which is `@Sendable` and so can't capture a `var`.
    private nonisolated final class Flag: @unchecked Sendable {
        var raised = false
    }

    private func fires(reading id: UUID, in store: SessionStore, when change: () -> Void) -> Bool {
        let flag = Flag()
        withObservationTracking {
            _ = store.changeCount(id)
        } onChange: {
            flag.raised = true
        }
        change()
        return flag.raised
    }

    @Test func eachChangeAddsOneToThatSessionsCount() {
        defer { clean() }
        let store = store()
        let a = UUID(), b = UUID()
        store.noteChange(for: a)
        store.noteChange(for: a)
        store.noteChange(for: b)
        #expect(store.changeCount(a) == 2)
        #expect(store.changeCount(b) == 1)
    }

    @Test func anotherSessionsEditDoesNotFire() {
        defer { clean() }
        let store = store()
        let a = UUID(), b = UUID()
        #expect(!fires(reading: a, in: store) { store.noteChange(for: b) })
    }

    @Test func itsOwnEditFires() {
        defer { clean() }
        let store = store()
        let a = UUID()
        #expect(fires(reading: a, in: store) { store.noteChange(for: a) })
    }
}
