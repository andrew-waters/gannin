import Foundation
import Observation
import Testing
@testable import Gannin

@MainActor
struct PerSessionTests {
    /// Set from `onChange`, which is `@Sendable` and so can't capture a `var`.
    private nonisolated final class Flag: @unchecked Sendable {
        var raised = false
    }

    /// Whether reading `id`'s value in a tracked block is told of `change`.
    private func fires(reading id: UUID, in values: PerSession<String>, when change: () -> Void) -> Bool {
        let flag = Flag()
        withObservationTracking {
            _ = values[id]
        } onChange: {
            flag.raised = true
        }
        change()
        return flag.raised
    }

    @Test func readsAndWritesByID() {
        let values = PerSession<String>()
        let a = UUID()
        #expect(values[a] == nil)
        values[a] = "one"
        #expect(values[a] == "one")
        values[a] = nil
        #expect(values[a] == nil)
    }

    @Test func anotherSessionsChangeDoesNotFire() {
        let values = PerSession<String>()
        let a = UUID(), b = UUID()
        values[a] = "a"
        #expect(!fires(reading: a, in: values) { values[b] = "b" })
    }

    @Test func itsOwnChangeFires() {
        let values = PerSession<String>()
        let a = UUID()
        values[a] = "a"
        #expect(fires(reading: a, in: values) { values[a] = "changed" })
    }

    @Test func aValueArrivingForASessionReadAsEmptyFires() {
        let values = PerSession<String>()
        let a = UUID()
        #expect(fires(reading: a, in: values) { values[a] = "first" })
    }

    @Test func clearingFires() {
        let values = PerSession<String>()
        let a = UUID()
        values[a] = "a"
        #expect(fires(reading: a, in: values) { values[a] = nil })
    }

    @Test func anEqualWriteDoesNotFire() {
        let values = PerSession<String>()
        let a = UUID()
        values[a] = "a"
        #expect(!fires(reading: a, in: values) { values[a] = "a" })
    }
}
