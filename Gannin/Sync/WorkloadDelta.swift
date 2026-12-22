import Foundation

/// A stored PR or issue as `WorkloadDelta` handles it: a core every store
/// shares, and a part only the workload fetch writes.
nonisolated protocol WorkloadStoredValue: Equatable, Sendable {
    associatedtype Core: Equatable & Sendable
    associatedtype Workload: Equatable & Sendable

    var id: String { get }
    var core: Core { get set }
    var workload: Workload? { get set }
    /// Whether no store has a part of it.
    var isEmpty: Bool { get }
    var coreUpdatedAt: Date? { get }
    var workloadUpdatedAt: Date? { get }
    /// This value with `incoming` laid over it, as the store's `merge` does.
    func merged(with incoming: Self) -> Self
}

/// What a workload save changes among an org's stored PRs or issues, worked
/// out away from the main actor against the values held when the save began
/// (`base`), and installed on the main actor by `apply(to:)`.
nonisolated struct WorkloadDelta<Value: WorkloadStoredValue>: Sendable {
    struct Entry: Sendable {
        let id: String
        /// The value as held when the delta was worked out; nil if none was.
        let base: Value?
        /// The fetched value to merge in; nil when the entry only removes the
        /// workload's part of one that left the snapshot.
        let incoming: Value?
        /// What the value becomes on top of `base`; nil removes it.
        let result: Value?
    }

    var entries: [Entry] = []

    /// The merge of `incoming` into `base` and the prune of what `incoming`
    /// leaves out, as the store's `merge` and `prune(.workload)` would do
    /// them, but only for the values they would change.
    ///
    /// With `onlyChangedWorkload`, a value whose workload part equals the
    /// held one isn't merged. A changes-only refresh carries what it didn't
    /// fetch over as it was, and merging that back would put its older labels
    /// over a label edit made since, at the same `updatedAt`.
    static func make(base: [String: Value], incoming: [Value], onlyChangedWorkload: Bool) -> Self {
        var merged: [String: Entry] = [:]
        var order: [String] = []
        for value in incoming {
            if onlyChangedWorkload, base[value.id]?.workload == value.workload { continue }
            // A value listed twice merges onto its own earlier merge.
            let existing = merged[value.id]?.result ?? base[value.id]
            let next = existing.map { $0.merged(with: value) } ?? value
            guard next != existing else { continue }
            if merged[value.id] == nil { order.append(value.id) }
            merged[value.id] = Entry(id: value.id, base: base[value.id], incoming: value, result: next)
        }
        var delta = Self(entries: order.compactMap { merged[$0] })
        let kept = Set(incoming.map(\.id))
        for (id, value) in base where !kept.contains(id) && value.workload != nil {
            var next = value
            next.workload = nil
            delta.entries.append(Entry(id: id, base: value, incoming: nil, result: next.isEmpty ? nil : next))
        }
        return delta
    }

    /// Installs each entry into `held`, in place. An entry whose held value
    /// still equals its `base` takes its `result`. One that has changed since
    /// (an edit, or another store's merge) is merged again with what is held
    /// now. Returns whether `held` changed.
    @discardableResult
    func apply(to held: inout [String: Value]) -> Bool {
        var changed = false
        for entry in entries {
            let current = held[entry.id]
            let next = current == entry.base ? entry.result : resolved(entry, current: current)
            guard next != current else { continue }
            held[entry.id] = next
            changed = true
        }
        return changed
    }

    /// The merge of an entry's fetch into `current`, which has changed since
    /// the entry's base. A part that changed keeps its held value unless the
    /// fetch is newer than it: at the same `updatedAt` the change is an
    /// optimistic edit the older fetch would otherwise undo, while a newer
    /// fetch, or one beside another store's newer merge, is merged as usual.
    private func resolved(_ entry: Entry, current: Value?) -> Value? {
        guard let incoming = entry.incoming else {
            guard var pruned = current else { return nil }
            pruned.workload = nil
            return pruned.isEmpty ? nil : pruned
        }
        guard let current else { return incoming }
        var next = current.merged(with: incoming)
        if current.core != entry.base?.core, !Self.isNewer(incoming.coreUpdatedAt, than: current.coreUpdatedAt) {
            next.core = current.core
        }
        if current.workload != entry.base?.workload, !Self.isNewer(incoming.workloadUpdatedAt, than: current.workloadUpdatedAt) {
            next.workload = current.workload
        }
        return next
    }

    private static func isNewer(_ incoming: Date?, than held: Date?) -> Bool {
        guard let incoming else { return false }
        guard let held else { return true }
        return incoming > held
    }
}
