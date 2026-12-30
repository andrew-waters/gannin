import Foundation
import Observation

/// One session's value, observed on its own. Reading `value` in a view's body
/// subscribes that view to this session alone.
@Observable
final class SessionSlot<Value: Equatable> {
    var value: Value?
}

/// A value for each session, read and written by session ID like a
/// dictionary, but observed per session: a view that reads `values[a]` re-runs
/// when `a`'s value changes and not when `b`'s does. A `[UUID: Value]` property
/// on an `@Observable` store is one observed property for every session, so
/// each session's change re-runs every view that read it.
///
/// Declare it `@ObservationIgnored` on the store: the store's own tracking
/// would add nothing, and the slots do the observing. Reading a session that
/// has no value yet makes its (empty) slot, so a view reading it re-runs when
/// the value first arrives. A slot is kept after its value is set to nil, as a
/// view may still be watching it.
///
/// Only a session's own value is observed. There is no way to read every
/// session's value at once here; a view that needs that should walk the
/// sessions it already observes and read each by ID.
typealias PerSession<Value: Equatable> = PerKey<UUID, Value>

/// `PerSession` under any key: a value for each, observed per key.
final class PerKey<Key: Hashable, Value: Equatable> {
    private var slots: [Key: SessionSlot<Value>] = [:]

    subscript(id: Key) -> Value? {
        get { slot(for: id).value }
        set {
            let slot = slot(for: id)
            // Skip an equal write, so a view isn't re-run for no change.
            if slot.value != newValue { slot.value = newValue }
        }
    }

    private func slot(for id: Key) -> SessionSlot<Value> {
        if let existing = slots[id] { return existing }
        let made = SessionSlot<Value>()
        slots[id] = made
        return made
    }
}
